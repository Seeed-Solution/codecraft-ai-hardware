use super::idf_prefix;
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
