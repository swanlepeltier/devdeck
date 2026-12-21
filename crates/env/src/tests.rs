// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use std::fs;

#[test]
fn reads_literal_dotenv_values_without_expansion() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(".env"), "# header\r\nROOT=first\r\nexport URL=\"http://example.test/${ROOT}#path\" # note\r\nLITERAL='$HOME # same'\r\nUNQUOTED=$ROOT # comment\r\nESCAPED=\"one\\ntwo\\\"three\"\r\nROOT=last\r\n").unwrap();
    let values = load(root.path(), ".env").unwrap();
    assert_eq!(values["ROOT"], "last");
    assert_eq!(values["URL"], "http://example.test/${ROOT}#path");
    assert_eq!(values["LITERAL"], "$HOME # same");
    assert_eq!(values["UNQUOTED"], "$ROOT");
    assert_eq!(values["ESCAPED"], "one\ntwo\"three");
}

#[test]
fn rejects_traversal_symlinks_and_non_regular_files() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let private = outside.path().join(".env");
    fs::write(&private, "KEY=private\n").unwrap();
    symlink(&private, root.path().join(".env")).unwrap();
    symlink(
        outside.path().join(".env.missing"),
        root.path().join(".env.dangling"),
    )
    .unwrap();
    symlink(outside.path(), root.path().join("linked")).unwrap();
    fs::create_dir(root.path().join(".env.directory")).unwrap();
    for path in [
        ".env",
        ".env.dangling",
        "linked/.env",
        "linked/.env.missing",
        "linked/../.env",
        "../.env",
        "/.env",
        ".env.directory",
        "config",
    ] {
        assert!(keys(root.path(), path).is_err(), "listed {path}");
        assert!(load(root.path(), path).is_err(), "accepted {path}");
        assert!(
            set(root.path(), path, "KEY", "replacement").is_err(),
            "wrote {path}"
        );
    }
    assert!(keys(&root.path().join("linked"), ".env.missing").is_err());
    assert!(load(&root.path().join("linked"), ".env").is_err());
    assert_eq!(fs::read_to_string(private).unwrap(), "KEY=private\n");
}

#[test]
fn set_updates_only_the_effective_assignment_and_preserves_comments() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".env.local");
    fs::write(
        &path,
        "# header\r\nKEY=old\r\n export KEY = 'last'  # keep\r\nOTHER=keep # another\r\n",
    )
    .unwrap();
    let value = " spaces ' \" \\ $HOME\n\t# end ";
    set(root.path(), ".env.local", "KEY", value).unwrap();
    assert_eq!(reveal(root.path(), ".env.local", "KEY").unwrap(), value);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# header\r\nKEY=old\r\n export KEY = \" spaces ' \\\" \\\\ $HOME\\n\\t# end \"  # keep\r\nOTHER=keep # another\r\n"
    );
    set(root.path(), ".env.local", "NEW", "literal").unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .ends_with("\r\nNEW=\"literal\"\r\n")
    );
}

#[test]
fn creates_new_files_with_private_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    set(root.path(), ".env", "CREATED", "value").unwrap();
    assert_eq!(
        fs::metadata(root.path().join(".env"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(load(root.path(), ".env").unwrap()["CREATED"], "value");
}

#[test]
fn parse_and_lookup_errors_never_include_file_contents() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".env");
    let malformed = "A='sensitive-unterminated\n";
    fs::write(&path, malformed).unwrap();
    assert!(!format!("{:#}", load(root.path(), ".env").unwrap_err()).contains("sensitive"));
    assert!(set(root.path(), ".env", "A", "fixed").is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), malformed);
    fs::write(&path, "A=sensitive-value\n").unwrap();
    assert!(
        !format!(
            "{:#}",
            reveal(root.path(), ".env", "sensitive-value").unwrap_err()
        )
        .contains("sensitive")
    );
}

fn git(root: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn creates_ignored_file_after_listing_its_absent_target() {
    let root = tempfile::tempdir().unwrap();
    let file = ".env.local";
    git(root.path(), &["init", "-q"]);
    fs::write(root.path().join(".gitignore"), ".env.local\n").unwrap();

    assert_eq!(
        keys(root.path(), file).unwrap(),
        serde_json::json!({"keys":[], "ignored":true, "tracked":false})
    );
    assert!(!root.path().join(file).exists());
    assert!(load(root.path(), file).is_err());
    assert!(reveal(root.path(), file, "CREATED").is_err());

    set(root.path(), file, "CREATED", "value").unwrap();
    assert_eq!(
        keys(root.path(), file).unwrap(),
        serde_json::json!({"keys":["CREATED"], "ignored":true, "tracked":false})
    );
    assert_eq!(reveal(root.path(), file, "CREATED").unwrap(), "value");
}

#[test]
fn reports_git_flags_without_returning_values() {
    let root = tempfile::tempdir().unwrap();
    let write = |name, contents| fs::write(root.path().join(name), contents).unwrap();
    write(".env", "Z=private\nA=other\n");
    assert_eq!(
        keys(root.path(), ".env").unwrap(),
        serde_json::json!({"keys":["A", "Z"], "ignored":false, "tracked":false})
    );
    git(root.path(), &["init", "-q"]);
    write(".gitignore", ".env\n.env.*\n");
    write(".env.tracked", "A=private\n");
    git(root.path(), &["add", "-f", "--", ".env.tracked"]);
    assert_eq!(
        keys(root.path(), ".env").unwrap(),
        serde_json::json!({"keys":["A", "Z"], "ignored":true, "tracked":false})
    );
    assert_eq!(
        keys(root.path(), ".env.tracked").unwrap(),
        serde_json::json!({"keys":["A"], "ignored":true, "tracked":true})
    );
    fs::remove_file(root.path().join(".env.tracked")).unwrap();
    assert_eq!(
        keys(root.path(), ".env.tracked").unwrap(),
        serde_json::json!({"keys":[], "ignored":true, "tracked":true})
    );
}
