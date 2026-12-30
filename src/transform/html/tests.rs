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

    #[test]
    fn keeps_template_literals_inside_script() {
        let input = b"<script>let r=/x/,a=`w1\n    w2 ${`c   d\te`}`;</script>";
        assert_eq!(minify(input).unwrap().as_slice(), input);
    }

    #[test]
    fn keeps_comments_used_by_frameworks_and_edge_includes() {
        for marker in [
            "<!---->",
            "<!-- -->",
            "<!--$-->",
            "<!--/$-->",
            "<!--$?-->",
            "<!--[-->",
            "<!--]-->",
            "<!--v-if-->",
            "<!--teleport start-->",
            "<!-- ko if: open -->",
            "<!-- /ko -->",
            "<!--lit-part abc=-->",
            "<!--qv q:key=1-->",
            "<!--Blazor:{\"type\": \"server\"}-->",
            "<!--esi <esi:include src=\"/a\"/> -->",
            "<!--#include virtual=\"/a\" -->",
            "<!--[if IE]><p>x</p><![endif]-->",
        ] {
            let input = format!("<div>{marker}<b>x</b><!-- old  note --></div>");
            let output = String::from_utf8(minify(input.as_bytes()).unwrap()).unwrap();
            assert_eq!(output, format!("<div>{marker}<b>x</b></div>"));
        }
    }

    #[test]
    fn keeps_content_after_an_abruptly_closed_comment() {
        let input = b"<!--><p>a</p><!-- two words --><p>b</p>";
        assert_eq!(minify(input).unwrap(), b"<!--><p>a</p><p>b</p>");
        let input = b"<p>a</p><!-- two words --!><p>b</p><!-- more words -->";
        assert_eq!(minify(input).unwrap(), b"<p>a</p><p>b</p>");
    }

    #[test]
    fn keeps_text_elements_and_preformatted_comments() {
        for input in [
            "<title>a <!-- two words --> b</title>",
            "<textarea>a <!-- two words --> b</textarea>",
            "<pre>a <!-- two words --> <b>b</b></pre>",
            "<SCRIPT>if(a<b)x=\"it's\";y='<!-- two words -->'</SCRIPT >",
            "<script><!-- <script> </script> <!-- two words --> --></script>",
            "<a title='<!-- two words -->' b=c'd>x</a>",
        ] {
            assert_eq!(minify(input.as_bytes()).unwrap(), input.as_bytes());
        }
        assert_eq!(
            minify(b"<p>1 < 2 it's</p><!-- two words --><script>x='<!-- a b -->'</script>")
                .unwrap(),
            b"<p>1 < 2 it's</p><script>x='<!-- a b -->'</script>"
        );
    }

    #[test]
    fn unclosed_markup_is_processed_in_linear_time() {
        for unit in [
            "<a",
            "<a \"",
            "<a b=\"",
            "<",
            "</",
            "<!",
            "<![CDATA[",
            "<script ",
        ] {
            let input = format!("<p>\"{}", unit.repeat(1024 * 1024 / unit.len()));
            let started = std::time::Instant::now();
            assert_eq!(minify(input.as_bytes()).unwrap(), input.as_bytes());
            // A quadratic scan needs minutes for this input.
            assert!(started.elapsed().as_secs() < 10, "{unit}");
        }
    }
}
