mod tests {
    use super::*;

    #[test]
    fn keeps_text_spacing_between_tspans() {
        let input = b"<text><tspan>A</tspan> <tspan>B</tspan></text>";
        assert_eq!(optimize(input).unwrap().as_slice(), input);
    }

    #[test]
    fn removes_comments_without_touching_cdata() {
        let input = b"<svg><!--drop--><![CDATA[<!--keep-->]]><path/></svg>";
        assert_eq!(
            optimize(input).unwrap(),
            b"<svg><![CDATA[<!--keep-->]]><path/></svg>"
        );
    }
}
