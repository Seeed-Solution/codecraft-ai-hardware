use super::{idf_directory, idf_prefix};
use std::fs;

#[test]
fn windows_uses_the_activated_sdk_script_as_one_python_argument() {
    let dir = tempfile::tempdir().unwrap();
    let sdk = dir.path().join("IDF & tools");
    let script = sdk.join("tools").join("idf.py");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, b"").unwrap();
    assert_eq!(
        idf_prefix(true, sdk.to_str()).unwrap(),
        ["python", script.to_str().unwrap()]
    );
    assert_eq!(idf_prefix(false, sdk.to_str()).unwrap(), ["idf.py"]);
}

#[test]
fn windows_requires_an_absolute_sdk_with_idf_py() {
    let empty = tempfile::tempdir().unwrap();
    for sdk in [None, Some(""), Some("relative"), empty.path().to_str()] {
        assert!(idf_prefix(true, sdk).is_err());
    }
    assert_eq!(idf_prefix(false, None).unwrap(), ["idf.py"]);
}

#[test]
fn idf_passes_normal_drive_directories_to_cmake_only_on_windows() {
    use std::path::Path;
    let extended = Path::new(r"\\?\D:\long project\build");
    assert_eq!(
        idf_directory(true, extended).unwrap(),
        r"D:\long project\build"
    );
    assert_eq!(
        idf_directory(false, extended).unwrap(),
        extended.to_str().unwrap()
    );
    for path in [
        r"C:\app",
        r"\\?\UNC\host\share",
        r"\\server\share",
        r"\\?\Volume{A}\app",
        r"\\?\d:relative",
    ] {
        assert_eq!(idf_directory(true, Path::new(path)).unwrap(), path);
    }
}

#[test]
fn windows_compile_commands_keep_paths_and_escaped_definition_quotes() {
    use super::lite::headers::compile_tokens;
    let command = r#""D:\ESP tools\xtensa-esp32s3-elf-gcc.exe" -DIDF_VER=\"v6.0.2\" @D:\out\toolchain\cflags -o main\main.c.obj -c D:/src/main.c"#;
    assert_eq!(
        compile_tokens(command, true).unwrap(),
        [
            "D:/ESP tools/xtensa-esp32s3-elf-gcc.exe",
            "-DIDF_VER=\"v6.0.2\"",
            "@D:/out/toolchain/cflags",
            "-o",
            "main/main.c.obj",
            "-c",
            "D:/src/main.c"
        ]
    );
    assert_eq!(
        compile_tokens(r"gcc dir\ name/file.c", false).unwrap(),
        ["gcc", "dir name/file.c"]
    );
    assert!(compile_tokens("gcc \"bad", true).is_err());
}

#[test]
fn firmware_input_accepts_cmake_drive_spelling_only_within_project() {
    use super::image::firmware_relative;
    use std::path::Path;
    let root = Path::new(r"\\?\D:\workspace");
    let config = Path::new(r"D:\workspace/app/sdkconfig");
    assert_eq!(
        firmware_relative(root, config, true).unwrap(),
        Path::new("app/sdkconfig")
    );
    assert!(firmware_relative(root, config, false).is_err());
    for other in [
        r"D:\workspace2/sdkconfig",
        r"C:\workspace/sdkconfig",
        r"D:\other/sdkconfig",
    ] {
        assert!(firmware_relative(root, Path::new(other), true).is_err());
    }
}

#[test]
fn gcc_files_keep_quoted_paths_and_drop_only_crlf_line_endings() {
    use super::lite::headers::gcc_words;
    let flags = "-mlongcalls\r\n-specs=\"D:/project space/specs/picolibc.specs\"\r\n";
    assert_eq!(
        gcc_words(flags).unwrap(),
        [
            "-mlongcalls",
            "-specs=D:/project space/specs/picolibc.specs"
        ]
    );
    assert_eq!(gcc_words(flags), gcc_words(&flags.replace("\r\n", "\n")));
    assert_eq!(
        gcc_words("D:/include\\ dir/header.h\r\n").unwrap(),
        ["D:/include dir/header.h"]
    );
    assert_eq!(gcc_words("invalid\rpath").unwrap(), ["invalid\rpath"]);
    assert!(gcc_words("\"unterminated\r\n").is_none());
}

#[test]
fn cmake_variant_requires_one_exact_value_with_either_native_newline() {
    use super::verify_cached_variant;
    for eol in ["\n", "\r\n"] {
        for ty in ["", ":STRING", ":UNINITIALIZED"] {
            let cache = format!("# native{eol}CODECRAFT_HARDWARE_VARIANT{ty}=dx{eol}OTHER=1{eol}");
            verify_cached_variant(&cache, "dx").unwrap();
            assert!(verify_cached_variant(&cache, "gx").is_err());
            assert!(verify_cached_variant(&cache.replace("=dx", "=dx "), "dx").is_err());
            assert!(verify_cached_variant(&cache.repeat(2), "dx").is_err());
        }
    }
    assert!(verify_cached_variant("OTHER=dx\r\n", "dx").is_err());
    assert!(verify_cached_variant(
        "CODECRAFT_HARDWARE_VARIANT=dx\r\nCODECRAFT_HARDWARE_VARIANT=gx\n",
        "dx"
    )
    .is_err());
}

#[test]
fn windows_response_preserves_long_compiler_and_linker_arguments() {
    use super::lite::headers::{gcc_response, gcc_words};
    let mut args = vec![
        r#"-DIDF_VER="v6.0.2""#.to_owned(),
        "-Wl,--Map=D:/example folder/main.map".into(),
        r"D:\directory with spaces\tail\".into(),
        "D:/user's folder/测试/main.c".into(),
        "-T".into(),
        "sections.ld".into(),
    ];
    args.extend((0..600).map(|i| format!("-ID:/CodeCraft Lite/examples/respeaker-lite--audio_meter/.codecraft/lite-sdk/components/{i}/include")));
    let text = gcc_response(&args).unwrap();
    assert!(text.encode_utf16().count() > 32_767);
    assert_eq!(gcc_words(&text).unwrap(), args);
    for bad in ["@other.rsp", "a\0b", "a\r", "a\n-o"] {
        assert!(gcc_response(&[bad.into()]).is_err());
    }
}
