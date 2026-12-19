//! The checked-in obs-sys bindings match what obs-sys-generate produces
//! from the pinned OBS Studio source.

use std::path::PathBuf;

fn read(variable: &str) -> (PathBuf, String) {
    let path = PathBuf::from(std::env::var_os(variable).unwrap_or_else(|| panic!("{variable} is not set")));
    let contents = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    (path, contents)
}

#[test]
fn bindings_current() {
    let (checked_in_path, checked_in) = read("CHECKED_IN_BINDINGS");
    let (_, generated) = read("GENERATED_BINDINGS");

    let first_difference = checked_in.lines().zip(generated.lines()).position(|(old, new)| old != new).or_else(|| {
        (checked_in.lines().count() != generated.lines().count())
            .then(|| checked_in.lines().count().min(generated.lines().count()))
    });
    if let Some(index) = first_difference {
        panic!(
            "{} is out of date from line {}; run `buck2 run //crates/obs-sys-generate:update`\nchecked in: {}\ngenerated:  {}",
            checked_in_path.display(),
            index + 1,
            checked_in.lines().nth(index).unwrap_or("<end of file>"),
            generated.lines().nth(index).unwrap_or("<end of file>"),
        );
    }
}
