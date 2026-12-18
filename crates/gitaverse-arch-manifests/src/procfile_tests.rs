use super::*;

#[test]
fn process_lines() {
    assert_eq!(
        process("web: node server.js"),
        Some(("web", "node server.js"))
    );
    assert_eq!(
        process("  release_1:  ./migrate  "),
        Some(("release_1", "./migrate"))
    );
    assert_eq!(process("# web: x"), None);
    assert_eq!(process("not a process"), None);
    assert_eq!(process("bad name: x"), None);
    assert_eq!(process(": x"), None);
}
