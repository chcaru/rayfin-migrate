//! Export the same synthetic projects that the reader and command tests use.

#![allow(
    clippy::unwrap_used,
    reason = "fixture export and assertions may panic"
)]

use std::{collections::BTreeSet, env, ffi::OsString, fs, io, path::Path};

use rfm_testkit::powerbi::{FIXTURES, Tree};

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = destination.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::write(target, fs::read(entry.path())?)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a fixture entry is neither a regular file nor a directory",
            ));
        }
    }
    Ok(())
}

fn dump(destination: &Path) -> io::Result<()> {
    fs::create_dir(destination)?;
    for &(id, build) in FIXTURES {
        let tree = build();
        copy_tree(tree.root(), &destination.join(id))?;
    }
    Ok(())
}

#[test]
#[ignore = "writes synthetic reference inputs to RFM_PBI_FIXTURE_DIR"]
fn dump_fixtures() {
    let directory = env::var_os("RFM_PBI_FIXTURE_DIR").expect("set RFM_PBI_FIXTURE_DIR");
    let directory = Path::new(&directory);
    dump(directory).unwrap_or_else(|error| {
        panic!("cannot write fixtures to {}: {error}", directory.display())
    });
}

fn names(root: &Path) -> BTreeSet<OsString> {
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

fn assert_same_tree(actual: &Path, expected: &Path) {
    let expected_names = names(expected);
    assert_eq!(names(actual), expected_names, "{}", actual.display());
    for name in expected_names {
        let actual = actual.join(&name);
        let expected = expected.join(name);
        if expected.is_dir() {
            assert_same_tree(&actual, &expected);
        } else {
            assert_eq!(
                fs::read(&actual).unwrap(),
                fs::read(expected).unwrap(),
                "{}",
                actual.display()
            );
        }
    }
}

#[test]
fn separate_exports_preserve_every_path_and_byte_without_overwriting() {
    let root = Tree::project();
    let first = root.root().join("first");
    let second = root.root().join("second");
    dump(&first).unwrap();
    dump(&second).unwrap();
    assert_eq!(
        dump(&first).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );

    assert_eq!(
        names(&first),
        FIXTURES
            .iter()
            .map(|&(id, _)| OsString::from(id))
            .collect::<BTreeSet<_>>()
    );
    for &(id, build) in FIXTURES {
        let expected = build();
        assert_same_tree(&first.join(id), expected.root());
    }
    assert_same_tree(&second, &first);
}

#[test]
fn a_fixture_is_created_outside_the_crate_and_removed_on_drop() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let root = {
        let tree = Tree::project();
        let root = tree.root().canonicalize().unwrap();
        assert!(!root.starts_with(crate_dir));
        root
    };
    assert!(!root.exists());
}
