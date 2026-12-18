//! Recipe checks without an SDK, Ninja, or a native compiler.
use super::*;

#[test]
fn wifi_scan_accepts_only_the_pinned_s3_prebuilt_libraries_and_search_path() {
    // ESP-IDF 6.0.2 esp_phy and esp_wifi link these archives by full path.
    // CMake repeats the Wi-Fi dependencies during static symbol resolution.
    let args = [
        "-specs={BUILD}/specs/picolibc.specs",
        "-Wl,--Map={BUILD}/wifi_scan.map",
        "-T",
        "memory.ld",
        "-T",
        "sections.ld",
        "-u",
        "include_esp_phy_override",
        "CMakeFiles/wifi_scan.elf.dir/project_elf_src_esp32s3.c.obj",
        "-o",
        "wifi_scan.elf",
        "-L{BUILD}/esp-idf/esp_system/ld",
        "-L{SDK}/components/esp_wifi/lib/esp32s3",
        "esp-idf/main/libmain.a",
        "esp-idf/esp_phy/libesp_phy.a",
        "esp-idf/esp_wifi/libesp_wifi.a",
        "{SDK}/components/esp_phy/lib/esp32s3/libbtbb.a",
        "{SDK}/components/esp_phy/lib/esp32s3/libphy.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libcore.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libespnow.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libmesh.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libnet80211.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libpp.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libsmartconfig.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libwapi.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libcore.a",
    ]
    .map(str::to_owned);
    link::validate(&args, "wifi_scan").unwrap();
    for extra in [
        "-L{SDK}/components/esp_wifi/lib",
        "-L{SDK}/components/esp_phy/lib/esp32s3",
        "-lcore",
        "{SDK}/components/esp_wifi/lib/esp32s3/libcustom.a",
        "{SDK}/components/esp_wifi/lib/esp32s3/libphy.a",
        "{SDK}/components/esp_phy/lib/esp32s3/libcore.a",
        "{SDK}/components/esp_phy/lib/esp32s3/librftest.a",
        "{SDK}/components/esp_wifi/lib/esp32/libpp.a",
        "{SDK}/components/esp_wifi/lib/../lib/esp32s3/libpp.a",
        "{BUILD}/components/esp_wifi/lib/esp32s3/libpp.a",
        "/producer/sdk/components/esp_wifi/lib/esp32s3/libpp.a",
    ] {
        let mut invalid = args.to_vec();
        invalid.push(extra.into());
        assert!(link::validate(&invalid, "wifi_scan").is_err(), "{extra}");
    }
}

#[test]
fn indicator_recipes_relocate_the_selected_build_without_importing_private_bsp_flags() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("producer with spaces");
    let sdk = tmp.path().join("sdk");
    let cc = tmp.path().join("tools/bin/xtensa-esp32s3-elf-gcc");
    let target = root.join("devices/sensecap-indicator/targets");
    let app = target.join("examples/touch_read");
    let source = app.join("main/main.c");
    let parent = root.join(".codecraft/builds/sensecap-indicator/touch_read");
    for path in [&sdk, cc.parent().unwrap(), source.parent().unwrap()] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(&cc, "").unwrap();
    fs::write(&source, "").unwrap();
    // These definitions are PRIVATE in the Indicator BSP CMakeLists.txt.
    for (variant, gx, other) in [("dx", 0, "gx"), ("gx", 1, "dx")] {
        let build = parent.join(variant);
        let dest = tmp.path().join(variant);
        for dir in ["config", "specs", "toolchain"] {
            fs::create_dir_all(build.join(dir)).unwrap();
        }
        fs::write(build.join("config/sdkconfig.h"), variant).unwrap();
        fs::write(build.join("specs/picolibc.specs"), "").unwrap();
        fs::write(
            build.join("toolchain/cflags"),
            "-specs=specs/picolibc.specs",
        )
        .unwrap();
        write(
            &build.join("project_description.json"),
            &json!({
                "project_path": app, "c_compiler": cc,
                "build_component_info": {"main": {"sources": [source]}}
            }),
        )
        .unwrap();
        let stage = |directory: &Path| {
            write(
                &build.join("compile_commands.json"),
                &json!([
                    {"file": target.join("bsp/src/bsp_touch.c"), "directory": build,
                     "arguments": [cc, format!("-DCODECRAFT_DISPLAY_GX={gx}")]},
                    {"file": source, "directory": directory, "arguments": [
                        cc, "-Iconfig", "@toolchain/cflags",
                        format!("-fdebug-prefix-map={}=/CODECRAFT_BUILD", build.display()),
                        format!("-fmacro-prefix-map={}=.", app.display()),
                        "-o", "main.c.obj", "-c", source
                    ]}
                ]),
            )
            .unwrap();
            headers::stage(&build, &sdk, &root, &dest)
        };
        assert_eq!(stage(&build).unwrap(), [
            "-I{BUILD}/config",
            "-specs={BUILD}/specs/picolibc.specs",
            "-fdebug-prefix-map={BUILD}=/CODECRAFT_BUILD",
            "-fmacro-prefix-map={PROJECT}/devices/sensecap-indicator/targets/examples/touch_read=.",
            "-fmacro-prefix-map={SOURCE}=./main/main.c",
            "-o", "{OBJECT}", "-c", "{SOURCE}"
        ]);
        assert_eq!(
            fs::read_to_string(dest.join("build/config/sdkconfig.h")).unwrap(),
            variant
        );
        fs::create_dir_all(parent.join(other)).unwrap();
        let error = stage(&parent.join(other)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("stale application compile command"),
            "{error}"
        );
    }
}
