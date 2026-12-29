//! mdview × Rune 最简示例。
//!
//! 只做一件事：用 Rune 原生 GPU 窗口渲染 mdview 的 `syntax-all.md` 测试样张，
//! 并放一个 `text_input` 用来实测中文输入法。
//!
//! 运行：
//!   cargo run --release
//!   cargo run -- --snap rune-demo.png
//!   cargo run -- --tree
//!
//! 说明：这个示例没有接 mdview 的停靠点/编辑内核，只验证 Rune 在当前平台的
//! 窗口、Markdown 渲染、中文文本 shaping 与输入法接入是否可用。

#![forbid(unsafe_code)]

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, ScrollSpec, TextEdit, col, row, text, text_input};
use rune_kit::{Kit, Markdown};

const DOC: &str = include_str!("../../../src-tauri/tests/fixtures/syntax-all.md");

struct State {
    /// 中文 IME 探针：Rune 的 TextEdit 自带组合态/历史/选区。
    input: TextEdit,
}

impl Default for State {
    fn default() -> Self {
        Self {
            input: TextEdit::default(),
        }
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let k = Kit::neutral(dark);
    let typed = s.input.text.chars().count();

    let header = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(
            text("mdview × Rune")
                .font(type_::TITLE)
                .color(t.text),
        )
        .child(
            text(format!("syntax-all.md · 输入 {typed} 字"))
                .font(type_::LABEL)
                .color(t.text_secondary),
        );

    let ime_probe = text_input(&s.input, type_::BODY)
        .key("ime-probe")
        .label("中文输入测试")
        .placeholder("在这里输入中文测 IME（例如：你好，世界）", t.text_secondary)
        .color(t.text)
        .w_full()
        .h(34.0)
        .px(10.0)
        .radius(8.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .focus_border(tok::accent(0, dark))
        .on_edit(|s: &mut State| &mut s.input);

    let document = col()
        .w_full()
        .padding(24.0)
        .child(Markdown::new(DOC).build(&k));

    col()
        .w_full()
        .h_full()
        .padding(20.0)
        .gap(12.0)
        .fill(t.bg)
        .child(header)
        .child(ime_probe)
        .child(
            col()
                .key("document-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(document),
        )
}

fn main() {
    rune::run(AppSpec::<State> {
        ..AppSpec::new(
            "mdview × Rune 最简示例",
            (960.0, 720.0),
            State::default,
            view,
        )
    });
}
