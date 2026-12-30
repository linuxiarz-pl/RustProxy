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
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn keeps_nested_template_literals() {
        let input = b"let a=`x ${`c   d`}`;";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn keeps_multiline_template_literal_after_a_slash() {
        let input = b"let r=/x/,a=`w1\n    w2`;";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn keeps_tabs_in_template_literals() {
        let input = b"let a=`x ${`c\td`}\t`;\t\n";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn keeps_continued_string_after_a_slash() {
        for newline in ["\n", "\r\n"] {
            let input = format!("x=a/2, s='a\\{newline}    b';{newline}");
            assert_eq!(minify(input.as_bytes()).unwrap(), input.as_bytes());
        }
    }

    #[test]
    fn keeps_strings_after_a_multiline_comment_that_opens_after_a_slash() {
        let input = b"x=a/b; /* first\n don't */\nz='e   f';\n";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn still_minifies_after_a_slash_and_a_comment_on_one_line() {
        let input = b"x=a/b; /* it's  one */\nlet  y = 1;\n";
        assert_eq!(
            minify(input).unwrap(),
            b"x=a/b; /* it's  one */\nlet y = 1;\n"
        );
    }
}
