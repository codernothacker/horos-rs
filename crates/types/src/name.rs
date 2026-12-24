/// How a name (DICOM PN) is written everywhere: `Family^Given^Middle` as `Family, Given Middle`.
/// The comma says which one is the family name. Uses the first filled group of the alphabetic,
/// ideographic and phonetic ones.
pub fn person_name(value: &str) -> String {
    let group = value
        .split('=')
        .find(|g| g.chars().any(|c| c != '^' && !c.is_whitespace()))
        .unwrap_or("");
    let words = |part: &str| part.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts = group.split('^').map(words);
    let family = parts.next().unwrap_or_default();
    let given: Vec<String> = parts.filter(|p| !p.is_empty()).collect();
    match (family.as_str(), given.join(" ").as_str()) {
        (name, "") | ("", name) => name.to_owned(),
        (family, given) => format!("{family}, {given}"),
    }
}

#[cfg(test)]
mod tests {
    use super::person_name;

    #[test]
    fn the_family_name_is_before_the_comma() {
        for (value, name) in [
            ("Test^Anna^Maria", "Test, Anna Maria"),
            ("Van  Test ^Anna^^Dr^", "Van Test, Anna Dr"),
            ("Test", "Test"),
            ("^Anna", "Anna"),
            ("^^=Yamada^Tarou", "Yamada, Tarou"),
            ("", ""),
        ] {
            assert_eq!(person_name(value), name);
        }
    }
}
