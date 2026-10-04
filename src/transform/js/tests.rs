mod tests {
    use super::*;

    #[test]
    fn keeps_regex_literals_and_asi_sensitive_newlines() {
        let input = b"const  r = /a  b[/*]/;  // keep\nreturn  value;\n";
        let output = String::from_utf8(minify(input).unwrap()).unwrap();
        assert!(output.contains("/a  b[/*]/;  // keep"));
        assert!(output.contains("return value"));
    }

    #[test]
    fn keeps_template_literal_whitespace() {
        let input = b"const  x = `a  b ${ value }`;\n";
        let output = String::from_utf8(minify(input).unwrap()).unwrap();
        assert_eq!(output, "const x = `a  b ${ value }`;\n");
    }
}
