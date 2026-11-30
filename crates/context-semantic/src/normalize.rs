/// The form two names must share to be one entity: lower case, single spaces, no space at the
/// ends.
pub fn normalized_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_and_spaces_do_not_make_two_names() {
        assert_eq!(normalized_name("  Crown   OS "), "crown os");
    }
}
