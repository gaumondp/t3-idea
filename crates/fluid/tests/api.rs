//! Behaviour tests for the public API. Fixtures are synthetic.

use std::ops::Range;
use t3idea_fluid::*;

fn s<'a>(text: &'a str, r: &Range<usize>) -> &'a str {
    &text[r.clone()]
}

fn toks(text: &str) -> Vec<(TokenKind, &str)> {
    scan_inline(text)
        .into_iter()
        .map(|t| (t.kind, &text[t.range]))
        .collect()
}

fn apply(text: &str, e: &TextEdit) -> String {
    format!(
        "{}{}{}",
        &text[..e.range.start],
        e.new_text,
        &text[e.range.end..]
    )
}

// ---------- FL-1: inline scanner ----------

#[test]
fn fl1_simple_variable() {
    use TokenKind::*;
    assert_eq!(
        toks("{name}"),
        vec![(Brace, "{"), (Variable, "name"), (Brace, "}")]
    );
}

#[test]
fn fl1_property_access() {
    use TokenKind::*;
    assert_eq!(
        toks("{user.address.city}"),
        vec![
            (Brace, "{"),
            (Variable, "user"),
            (Property, "address"),
            (Property, "city"),
            (Brace, "}")
        ]
    );
}

#[test]
fn fl1_viewhelper_call_with_arguments() {
    use TokenKind::*;
    assert_eq!(
        toks("{f:format.date(date: now, format: 'Y')}"),
        vec![
            (Brace, "{"),
            (ViewHelper, "f:format.date"),
            (Paren, "("),
            (ArgumentName, "date"),
            (Variable, "now"),
            (ArgumentName, "format"),
            (String, "'Y'"),
            (Paren, ")"),
            (Brace, "}")
        ]
    );
}

#[test]
fn fl1_pipe() {
    use TokenKind::*;
    assert_eq!(
        toks("{value -> f:format.html()}"),
        vec![
            (Brace, "{"),
            (Variable, "value"),
            (Pipe, "->"),
            (ViewHelper, "f:format.html"),
            (Paren, "("),
            (Paren, ")"),
            (Brace, "}")
        ]
    );
}

#[test]
fn fl1_number_and_operator() {
    use TokenKind::*;
    assert_eq!(
        toks("{a + 12}"),
        vec![
            (Brace, "{"),
            (Variable, "a"),
            (Operator, "+"),
            (Number, "12"),
            (Brace, "}")
        ]
    );
    assert!(toks("{a == 'x'}").contains(&(Operator, "==")));
}

#[test]
fn fl1_nested_braces() {
    let t = "{f:if(then: {a: 1})}";
    let all = scan_inline(t);
    assert_eq!(all.last().unwrap().range.end, t.len());
    let names: Vec<_> = all
        .iter()
        .filter(|k| k.kind == TokenKind::ArgumentName)
        .map(|k| &t[k.range.clone()])
        .collect();
    assert_eq!(names, vec!["then", "a"]);
}

#[test]
fn fl1_string_with_escaped_quote() {
    let t = r"{f:translate(key: 'it\'s')}";
    let strings: Vec<_> = scan_inline(t)
        .into_iter()
        .filter(|k| k.kind == TokenKind::String)
        .map(|k| &t[k.range])
        .collect();
    assert_eq!(strings, vec![r"'it\'s'"]);
}

#[test]
fn fl1_inside_attribute_value() {
    let t = r#"<a href="{f:uri.page(pageUid: 5)}">x</a>"#;
    assert!(toks(t).contains(&(TokenKind::ViewHelper, "f:uri.page")));
}

#[test]
fn fl1_ternary_colon_is_not_an_argument_name() {
    let t = "{a ? b : c}";
    assert!(
        scan_inline(t)
            .iter()
            .all(|k| k.kind != TokenKind::ArgumentName)
    );
}

#[test]
fn fl1_vue_and_js_left_untouched() {
    assert!(toks("<p>{{ message }}</p>").is_empty());
    assert_eq!(toks("{{ a }} {b}").len(), 3);
    assert_eq!(toks("const s = `${name}`; {x}").len(), 3);
}

#[test]
fn fl1_script_and_style_bodies_left_untouched() {
    let t = "<script>var o = {a: 1}; var q = {b};</script>{c}";
    assert_eq!(toks(t).len(), 3);
    assert!(toks("<STYLE type=\"x\">a{color:red}</STYLE>").is_empty());
    let t = r#"<script src="{f:uri.resource(path: 'a.js')}"></script>"#;
    assert!(toks(t).contains(&(TokenKind::ViewHelper, "f:uri.resource")));
}

#[test]
fn fl1_non_expression_braces_ignored() {
    assert!(toks("a { b } c").is_empty());
    assert!(toks("{}").is_empty());
}

#[test]
fn fl1_unterminated_brace_does_not_hide_later_expression() {
    assert_eq!(
        toks("{abc {d}"),
        vec![
            (TokenKind::Brace, "{"),
            (TokenKind::Variable, "d"),
            (TokenKind::Brace, "}")
        ]
    );
}

// ---------- FL-3: namespaces ----------

#[test]
fn fl3_defaults() {
    let ns = Namespaces::defaults();
    assert!(
        ns.get("f")
            .contains(&"TYPO3Fluid\\Fluid\\ViewHelpers".to_string())
    );
    assert_eq!(ns.get("core"), ["TYPO3\\CMS\\Core\\ViewHelpers"]);
    assert!(ns.get("nope").is_empty());
}

#[test]
fn fl3_namespace_declaration() {
    let ns = Namespaces::resolve("{namespace x=Vendor\\Ext\\ViewHelpers}\n<x:a/>", &[]);
    assert_eq!(ns.get("x"), ["Vendor\\Ext\\ViewHelpers"]);
    let ns = Namespaces::resolve("{namespace  my = A\\B\\ViewHelpers }", &[]);
    assert_eq!(ns.get("my"), ["A\\B\\ViewHelpers"]);
    assert!(!ns.get("f").is_empty(), "defaults are kept");
}

#[test]
fn fl3_xmlns_declaration() {
    let t = r#"<html xmlns:x="http://typo3.org/ns/Vendor/Ext/ViewHelpers" data-namespace-typo3-fluid="true">"#;
    let ns = Namespaces::resolve(t, &[]);
    assert_eq!(ns.get("x"), ["Vendor\\Ext\\ViewHelpers"]);
}

#[test]
fn fl3_xmlns_f_form() {
    let t = r#"<html xmlns:f="http://typo3.org/ns/TYPO3/CMS/Fluid/ViewHelpers" data-namespace-typo3-fluid="true">"#;
    let ns = Namespaces::resolve(t, &[]);
    // declared namespace first, the defaults stay as fallback
    assert_eq!(ns.get("f")[0], "TYPO3\\CMS\\Fluid\\ViewHelpers");
    assert!(
        ns.get("f")
            .contains(&"TYPO3Fluid\\Fluid\\ViewHelpers".to_string())
    );
    let t = r#"<html xmlns:f="http://typo3.org/ns/TYPO3/Fluid/ViewHelpers">"#;
    assert!(
        Namespaces::resolve(t, &[])
            .get("f")
            .contains(&"TYPO3Fluid\\Fluid\\ViewHelpers".to_string())
    );
}

#[test]
fn fl3_foreign_xmlns_ignored() {
    let t = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:foo="http://example.com/x">"#;
    let ns = Namespaces::resolve(t, &[]);
    assert!(ns.get("foo").is_empty());
}

#[test]
fn fl3_later_declaration_wins() {
    let t = "{namespace x=A\\VH}\n{namespace x=B\\VH}";
    assert_eq!(Namespaces::resolve(t, &[]).get("x"), ["B\\VH"]);
    let t = "{namespace x=A\\VH}\n<html xmlns:x=\"http://typo3.org/ns/C/VH\">";
    assert_eq!(Namespaces::resolve(t, &[]).get("x"), ["C\\VH"]);
}

#[test]
fn fl3_extra_namespaces_and_several_per_prefix() {
    let ns = Namespaces::resolve("", &[("x", "A\\VH"), ("x", "B\\VH"), ("y", "C\\VH")]);
    assert_eq!(ns.get("x"), ["A\\VH", "B\\VH"]);
    assert_eq!(ns.get("y"), ["C\\VH"]);
    // extra replaces a default
    let ns = Namespaces::resolve("", &[("core", "Mine\\VH")]);
    assert_eq!(ns.get("core"), ["Mine\\VH"]);
    // the template wins over extra
    let ns = Namespaces::resolve("{namespace x=T\\VH}", &[("x", "A\\VH")]);
    assert_eq!(ns.get("x"), ["T\\VH"]);
}

// ---------- FL-2 / FL-4 / FL-6 helpers: usages ----------

#[test]
fn usage_tag_form() {
    let t = r#"<x:foo.bar a="1" b='{v}' c />"#;
    let u = find_viewhelpers(t);
    assert_eq!(u.len(), 1);
    let u = &u[0];
    assert_eq!(u.form, UsageForm::Tag);
    assert_eq!((u.prefix.as_str(), u.name.as_str()), ("x", "foo.bar"));
    assert_eq!(s(t, &u.range), "x:foo.bar");
    assert_eq!(s(t, &u.name_range), "foo.bar");
    assert_eq!(s(t, &u.span), t);
    let names: Vec<_> = u.arguments.iter().map(|a| s(t, &a.name_range)).collect();
    assert_eq!(names, vec!["a", "b", "c"]);
    assert_eq!(s(t, u.arguments[0].value.as_ref().unwrap()), "1");
    assert!(u.arguments[0].literal);
    assert_eq!(s(t, u.arguments[1].value.as_ref().unwrap()), "{v}");
    assert!(!u.arguments[1].literal);
    assert!(u.arguments[2].value.is_none());
}

#[test]
fn usage_ignores_closing_tags_plain_html_comparisons_and_comments() {
    assert!(find_viewhelpers("<div a=\"1\"></div> a < b").is_empty());
    assert_eq!(find_viewhelpers("<f:if condition=\"x\">y</f:if>").len(), 1);
    assert!(find_viewhelpers("<!-- <f:if condition=\"x\"> -->").is_empty());
}

#[test]
fn usage_tag_value_containing_gt() {
    let t = r#"<f:if condition="{a > b}">y</f:if>"#;
    let u = find_viewhelpers(t);
    assert_eq!(u.len(), 1);
    assert_eq!(s(t, &u[0].span), r#"<f:if condition="{a > b}">"#);
}

#[test]
fn usage_inline_form() {
    let t = "x {x:foo.bar(a: 'q', b: items)} y";
    let u = find_viewhelpers(t);
    assert_eq!(u.len(), 1);
    let u = &u[0];
    assert_eq!(u.form, UsageForm::Inline);
    assert_eq!(s(t, &u.range), "x:foo.bar");
    assert_eq!(s(t, &u.span), "x:foo.bar(a: 'q', b: items)");
    assert_eq!(s(t, u.arguments[0].value.as_ref().unwrap()), "q");
    assert!(u.arguments[0].literal);
    assert_eq!(s(t, u.arguments[1].value.as_ref().unwrap()), "items");
    assert!(!u.arguments[1].literal);
}

#[test]
fn usage_inline_pipe_and_nested_arguments() {
    let t = "{v -> x:name()}";
    let u = find_viewhelpers(t);
    assert_eq!((u[0].prefix.as_str(), u[0].name.as_str()), ("x", "name"));
    assert!(u[0].arguments.is_empty());

    let t = "{f:render(partial: 'P', arguments: {a: 1, b: 2})}";
    let u = find_viewhelpers(t);
    let names: Vec<_> = u[0].arguments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["partial", "arguments"]);
    assert_eq!(
        s(t, u[0].arguments[1].value.as_ref().unwrap()),
        "{a: 1, b: 2}"
    );
}

#[test]
fn usage_sorted_by_position_and_mixed() {
    let t = r#"<f:if condition="{f:translate(key: 'a')}"><x:y/></f:if>{f:debug()}"#;
    let u = find_viewhelpers(t);
    let names: Vec<_> = u.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, vec!["if", "translate", "y", "debug"]);
}

#[test]
fn usage_class_candidates() {
    let t = "<f:format.html/>{namespace x=Vendor\\Ext\\ViewHelpers}{x:a.b.c()}";
    let ns = Namespaces::resolve(t, &[]);
    let u = find_viewhelpers(t);
    assert!(
        u[0].class_candidates(&ns)
            .contains(&"TYPO3Fluid\\Fluid\\ViewHelpers\\Format\\HtmlViewHelper".to_string())
    );
    assert_eq!(
        u[1].class_candidates(&ns),
        ["Vendor\\Ext\\ViewHelpers\\A\\B\\CViewHelper"]
    );
    let ns = Namespaces::resolve("", &[("x", "A\\VH"), ("x", "B\\VH\\")]);
    assert_eq!(
        u[1].class_candidates(&ns),
        ["A\\VH\\A\\B\\CViewHelper", "B\\VH\\A\\B\\CViewHelper"]
    );
    assert!(u[1].class_candidates(&Namespaces::defaults()).is_empty());
}

// ---------- FL-4: references, sections ----------

#[test]
fn fl4_render_partial_and_section_tag() {
    let ns = Namespaces::defaults();
    let t = r#"<f:render partial="Foo/Bar" arguments="{a: 1}" /><f:render section="Main" />"#;
    let r = find_references(t, &ns);
    assert_eq!(r.len(), 2);
    assert_eq!(
        (r[0].kind, r[0].name.as_str()),
        (RefKind::Partial, "Foo/Bar")
    );
    assert_eq!(s(t, &r[0].range), "Foo/Bar");
    assert_eq!((r[1].kind, r[1].name.as_str()), (RefKind::Section, "Main"));
    assert_eq!(s(t, &r[1].range), "Main");
}

#[test]
fn fl4_render_inline_both() {
    let ns = Namespaces::defaults();
    let t = "{f:render(partial: 'P/Q', section: \"S\")}";
    let r = find_references(t, &ns);
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].kind, s(t, &r[0].range)), (RefKind::Partial, "P/Q"));
    assert_eq!((r[1].kind, s(t, &r[1].range)), (RefKind::Section, "S"));
}

#[test]
fn fl4_layout_tag_and_inline() {
    let ns = Namespaces::defaults();
    let t = r#"<f:layout name="Default"/>{f:layout(name: 'Other')}"#;
    let r = find_references(t, &ns);
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(|x| x.kind == RefKind::Layout));
    assert_eq!(s(t, &r[0].range), "Default");
    assert_eq!(s(t, &r[1].range), "Other");
}

#[test]
fn fl4_dynamic_names_skipped_and_prefix_checked() {
    let ns = Namespaces::defaults();
    assert!(find_references(r#"<f:render partial="{p}"/>"#, &ns).is_empty());
    assert!(find_references("{f:render(partial: p)}", &ns).is_empty());
    assert!(find_references(r#"<x:render partial="a"/>"#, &ns).is_empty());
    let t = "{namespace x=TYPO3Fluid\\Fluid\\ViewHelpers}<x:render partial=\"a\"/>";
    let ns = Namespaces::resolve(t, &[]);
    assert_eq!(find_references(t, &ns).len(), 1);
}

#[test]
fn fl4_find_sections() {
    let ns = Namespaces::defaults();
    let t =
        r#"<f:section name="Main">a</f:section><f:section name='Other'/><f:render section="X"/>"#;
    let r = find_sections(t, &ns);
    let names: Vec<_> = r.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, vec!["Main", "Other"]);
    assert_eq!(s(t, &r[0].range), "Main");
    assert!(r.iter().all(|x| x.kind == RefKind::Section));
}

// ---------- FL-5: variables ----------

#[test]
fn fl5_for_declares_as_iteration_key() {
    let ns = Namespaces::defaults();
    let t = r#"<f:for each="{items}" as="item" iteration="it" key="k">X</f:for>"#;
    assert_eq!(variables_at(t, t.len(), &ns), ["item", "it", "k"]);
    assert!(variables_at(t, 0, &ns).is_empty());
}

#[test]
fn fl5_offset_inside_own_value_not_included() {
    let ns = Namespaces::defaults();
    let t = r#"<f:for each="{items}" as="item">"#;
    let off = t.find("item").unwrap() + 2;
    assert!(variables_at(t, off, &ns).is_empty());
}

#[test]
fn fl5_variable_tag_inline_and_pipe() {
    let ns = Namespaces::defaults();
    let t = "<f:variable name=\"a\" value=\"1\"/>{f:variable(name: 'b', value: 2)}{x -> f:variable(name: 'c')}";
    assert_eq!(variables_at(t, t.len(), &ns), ["a", "b", "c"]);
}

#[test]
fn fl5_alias_and_render_arguments() {
    let ns = Namespaces::defaults();
    let t = r#"<f:alias map="{one: a, two: b}"/><f:render partial="P" arguments="{foo: 1, bar: {z: 2}}"/>"#;
    assert_eq!(variables_at(t, t.len(), &ns), ["one", "two", "foo", "bar"]);
}

#[test]
fn fl5_component_param_and_dedupe() {
    let ns = Namespaces::defaults();
    let t = r#"<fc:param name="title" type="string"/><f:variable name="title" value="1"/>"#;
    assert_eq!(variables_at(t, t.len(), &ns), ["title"]);
}

// ---------- FL-7: intentions ----------

#[test]
fn fl7_inline_to_tag_with_arguments() {
    let t = "a {f:translate(key: 'hello', extensionName: ext, n: 3)} b";
    let e = inline_to_tag(t, t.find("key").unwrap()).unwrap();
    assert_eq!(
        apply(t, &e),
        r#"a <f:translate key="hello" extensionName="{ext}" n="3" /> b"#
    );
}

#[test]
fn fl7_inline_to_tag_without_arguments_and_pipe() {
    let t = "{f:debug()}";
    assert_eq!(apply(t, &inline_to_tag(t, 3).unwrap()), "<f:debug />");
    let t = "{title -> f:format.html()}";
    assert_eq!(
        apply(t, &inline_to_tag(t, 0).unwrap()),
        "<f:format.html>{title}</f:format.html>"
    );
    let t = "{t -> f:format.crop(maxCharacters: 10)}";
    assert_eq!(
        apply(t, &inline_to_tag(t, 5).unwrap()),
        r#"<f:format.crop maxCharacters="10">{t}</f:format.crop>"#
    );
}

#[test]
fn fl7_inline_to_tag_refusals() {
    // inside a tag attribute
    let t = r#"<a title="{f:translate(key: 'x')}">"#;
    assert!(inline_to_tag(t, t.find("key").unwrap()).is_none());
    // not a ViewHelper
    assert!(inline_to_tag("{foo.bar}", 2).is_none());
    // offset outside
    assert!(inline_to_tag("x {f:debug()}", 0).is_none());
    // value that cannot sit in a double-quoted attribute
    assert!(inline_to_tag("{f:x(a: 'say \"hi\"')}", 4).is_none());
    // more than one ViewHelper
    assert!(inline_to_tag("{f:a() -> f:b()}", 3).is_none());
}

#[test]
fn fl7_tag_to_inline() {
    let t = r#"x <f:translate key="hello" extensionName="{ext}" /> y"#;
    let e = tag_to_inline(t, t.find("key").unwrap()).unwrap();
    assert_eq!(
        apply(t, &e),
        "x {f:translate(key: 'hello', extensionName: ext)} y"
    );
}

#[test]
fn fl7_tag_to_inline_content_and_empty_and_escape() {
    let t = "<f:format.html>{title}</f:format.html>";
    assert_eq!(
        apply(t, &tag_to_inline(t, 3).unwrap()),
        "{title -> f:format.html()}"
    );
    let t = "<f:debug></f:debug>";
    assert_eq!(apply(t, &tag_to_inline(t, 3).unwrap()), "{f:debug()}");
    let t = r#"<f:translate key="it's"/>"#;
    assert_eq!(
        apply(t, &tag_to_inline(t, 3).unwrap()),
        r"{f:translate(key: 'it\'s')}"
    );
}

/// Fluid 5 (`TemplateParser::recursiveArrayHandler`): an inline quoted string goes through the
/// same `buildArgumentObjectTree` as an attribute value, while an inline number becomes an int
/// or a float and `true`, `false`, `null` become variable reads. Only a quoted string has the
/// same meaning in both syntaxes.
#[test]
fn fl7_tag_to_inline_keeps_attribute_values_as_strings() {
    for (value, inline) in [
        ("1.50", "'1.50'"),
        ("3", "'3'"),
        ("true", "'true'"),
        ("null", "'null'"),
        ("{price}", "price"),
    ] {
        let t = format!(r#"<f:variable name="p" value="{value}"/>"#);
        assert_eq!(
            apply(&t, &tag_to_inline(&t, 3).unwrap()),
            format!("{{f:variable(name: 'p', value: {inline})}}"),
            "{value}"
        );
    }
}

#[test]
fn fl7_inline_to_tag_refuses_literals_that_change_type_in_an_attribute() {
    for value in ["true", "false", "null", "1.50", "007"] {
        let t = format!("{{f:variable(name: 'p', value: {value})}}");
        assert!(inline_to_tag(&t, 3).is_none(), "{value}");
    }
    // A plain integer reads the same for an int or a string argument.
    let t = "{t -> f:format.crop(maxCharacters: 10)}";
    assert!(inline_to_tag(t, 5).is_some());
}

#[test]
fn fl7_comment_to_fluid_refuses_a_comment_that_holds_a_fluid_comment() {
    let ns = Namespaces::defaults();
    let t = "<!-- see <f:comment>x</f:comment> -->";
    assert!(comment_to_fluid(t, 6, &ns).is_none());
}

#[test]
fn fl7_tag_to_inline_refusals() {
    let t = r#"<f:if condition="x"><b>y</b></f:if>"#;
    assert!(tag_to_inline(t, 3).is_none());
    assert!(tag_to_inline("<div/>", 2).is_none());
    assert!(tag_to_inline("<f:if condition=\"x\">", 30).is_none());
}

#[test]
fn fl7_comment_to_fluid() {
    let ns = Namespaces::defaults();
    let t = "a <!-- hello --> b";
    let e = comment_to_fluid(t, t.find("hello").unwrap(), &ns).unwrap();
    assert_eq!(apply(t, &e), "a <f:comment> hello </f:comment> b");
    assert!(comment_to_fluid(t, 0, &ns).is_none());
    let t = "<!--[if IE]>x<![endif]-->";
    assert!(comment_to_fluid(t, 6, &ns).is_none());
}
