use super::*;
use crate::theme::hex;

fn rgb(c: Rgba) -> [f32; 3] {
    let [r, g, b, _] = c.to_array();
    [r, g, b]
}

fn assert_token(
    kind: TokenKind,
    light: u32,
    dark: u32,
    italic: bool,
    semibold: bool,
    bg: Option<(u32, u32)>,
) {
    let light_pal = Palette::new(false);
    let dark_pal = Palette::new(true);
    let lp = token_paint(kind, &light_pal);
    let dp = token_paint(kind, &dark_pal);
    assert_eq!(rgb(lp.color), rgb(hex(light)));
    assert_eq!(rgb(dp.color), rgb(hex(dark)));
    assert_eq!(lp.italic, italic);
    assert_eq!(dp.italic, italic);
    assert_eq!(lp.semibold, semibold);
    assert_eq!(dp.semibold, semibold);
    match bg {
        Some((lb, db)) => {
            assert_eq!(rgb(lp.bg.expect("light bg")), rgb(hex(lb)));
            assert_eq!(rgb(dp.bg.expect("dark bg")), rgb(hex(db)));
        }
        None => {
            assert!(lp.bg.is_none());
            assert!(dp.bg.is_none());
        }
    }
}

#[test]
fn underline_and_bold_styles_reach_text_attrs() {
    let pal = Palette::new(false);
    let base = BaseStyle {
        family: FontKind::Sans,
        size: 16.0,
        line_height: 22.0,
        weight: Weight::NORMAL,
        color: pal.fg,
        italic: false,
    };
    let attrs = attrs_for(
        &base,
        TStyle {
            bold: true,
            underline: true,
            strike: true,
            ..Default::default()
        },
        None,
        &pal,
    );
    assert_eq!(attrs.weight, Weight::BOLD);
    assert_eq!(
        attrs.text_decoration.underline,
        cosmic_text::UnderlineStyle::Single
    );
    assert!(attrs.text_decoration.strikethrough);

    let md = MdStyle {
        strong: true,
        underline: true,
        ..Default::default()
    };
    let st = span_style(&Span {
        kind: SpanKind::Text,
        byte: 0..1,
        text: "x".to_owned(),
        style: md,
    });
    assert!(st.bold && st.underline);
}

#[test]
fn token_palette_matches_design_tokens() {
    assert_token(TokenKind::Comment, 0x6e7781, 0x8b949e, true, false, None);
    assert_token(TokenKind::Keyword, 0xcf222e, 0xff7b72, false, false, None);
    assert_token(TokenKind::Type, 0x953800, 0xffa657, false, false, None);
    assert_token(TokenKind::Literal, 0x0550ae, 0x79c0ff, false, false, None);
    assert_token(TokenKind::String, 0x0a3069, 0xa5d6ff, false, false, None);
    assert_token(TokenKind::Number, 0x0550ae, 0x79c0ff, false, false, None);
    assert_token(TokenKind::Function, 0x8250df, 0xd2a8ff, false, false, None);
    assert_token(TokenKind::Variable, 0x953800, 0xffa657, false, false, None);
    assert_token(TokenKind::Tag, 0x116329, 0x7ee787, false, false, None);
    assert_token(TokenKind::Attribute, 0x0550ae, 0x79c0ff, false, false, None);
    assert_token(TokenKind::Macro, 0x8250df, 0xd2a8ff, false, true, None);
    assert_token(
        TokenKind::Annotation,
        0x0550ae,
        0x79c0ff,
        false,
        false,
        None,
    );
    assert_token(TokenKind::Operator, 0x57606a, 0xc9d1d9, false, false, None);
    assert_token(
        TokenKind::Inserted,
        0x116329,
        0x3fb950,
        false,
        false,
        Some((0xe6ffec, 0x12261e)),
    );
    assert_token(
        TokenKind::Deleted,
        0xcf222e,
        0xf85149,
        false,
        false,
        Some((0xffebe9, 0x25171c)),
    );
}

#[test]
fn diff_token_backgrounds_are_collected() {
    let pal = Palette::new(false);
    let mut inline = InlineOut::new();
    inline.push_whole("+ new\n- old\n", 0..12, TStyle::default(), None);
    inline.paints.push((
        0..5,
        TokenPaint {
            bg: Some(pal.syn_inserted_bg),
            ..token_paint(TokenKind::Inserted, &pal)
        },
    ));
    inline.paints.push((
        6..11,
        TokenPaint {
            bg: Some(pal.syn_deleted_bg),
            ..token_paint(TokenKind::Deleted, &pal)
        },
    ));
    let bgs = inline.bgs();
    assert_eq!(bgs.len(), 2);
    assert_eq!(bgs[0].0, 0..5);
    assert_eq!(rgb(bgs[0].1), rgb(pal.syn_inserted_bg));
    assert_eq!(bgs[1].0, 6..11);
    assert_eq!(rgb(bgs[1].1), rgb(pal.syn_deleted_bg));
}
