mod tests {
    use super::*;

    #[test]
    fn keeps_semantic_inline_whitespace() {
        let input = b"<span>Hello</span> <span>world</span>";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn strips_only_safe_comments() {
        let input = b"<div><!-- remove --><b>x</b></div>";
        assert_eq!(minify(input).unwrap(), b"<div><b>x</b></div>");
    }

    #[test]
    fn preserves_comment_syntax_inside_script() {
        let input = b"<script>const value = '<!--keep-->';</script>";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }
}
