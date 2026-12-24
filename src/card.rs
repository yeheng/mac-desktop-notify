use crate::model::{ActionResolution, DeliveryState};
use crate::model::{CardPayload, Urgency};
use unicode_segmentation::UnicodeSegmentation;
/// 正文的一块：围栏代码块（各行原样），或去掉 Markdown 记号的文字（一行一项）。
/// 代码块按行存而不是拼成一个字符串：空行、末尾换行在 join/split 之间会走样。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyBlock {
    Code(Vec<String>),
    Text(Vec<String>),
}

/// 把 Markdown 正文切成块：围栏代码块原样成块（围栏行自己和语言标注不进
/// 内容）；其余行去掉标题井号和强调符号，列表符号保留（它承载语义）。
/// 横幅的 [`plain_text`] 和历史面板的展开视图共用这一份解析。
pub fn body_blocks(markdown: &str) -> Vec<BodyBlock> {
    let mut blocks: Vec<BodyBlock> = Vec::new();
    let mut text: Vec<String> = Vec::new();
    let mut code: Option<Vec<String>> = None;
    for line in markdown.lines() {
        if line.trim_start().starts_with("```") {
            if let Some(lines) = code.take() {
                blocks.push(BodyBlock::Code(lines));
            } else {
                flush_text(&mut text, &mut blocks);
                code = Some(Vec::new());
            }
            continue;
        }
        match &mut code {
            Some(lines) => lines.push(line.to_owned()),
            None => text.push(plain_line(line)),
        }
    }
    if let Some(lines) = code {
        blocks.push(BodyBlock::Code(lines));
    }
    flush_text(&mut text, &mut blocks);
    blocks
}

fn flush_text(text: &mut Vec<String>, blocks: &mut Vec<BodyBlock>) {
    if !text.is_empty() {
        blocks.push(BodyBlock::Text(std::mem::take(text)));
    }
}

fn plain_line(line: &str) -> String {
    line.trim_start()
        .trim_start_matches('#')
        .trim_start()
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace("~~", "")
}

/// Markdown → 纯文本的最小降级：各块按行拼起来，代码块保留原文。
pub fn plain_text(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    for block in body_blocks(markdown) {
        match block {
            BodyBlock::Code(lines) => {
                for line in lines {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            BodyBlock::Text(lines) => {
                for line in lines {
                    let mut line = line;
                    if line.len() > 240
                        && let Some((end, _)) = line.grapheme_indices(true).nth(240)
                    {
                        line.truncate(end);
                        line.push('…');
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        }
    }
    out.trim_end().to_owned()
}

#[derive(Clone, Debug)]
pub struct ToastCopy {
    pub title: String,
    pub context: String,
    pub body: String,
}

pub(crate) fn heading(item: &CardPayload) -> (String, String) {
    let source = item.source.as_deref().or_else(|| item.grouping_key());
    let title = item.title.trim();
    let display_title = if title.is_empty() {
        source.unwrap_or("通知")
    } else {
        title
    };
    let mut context = Vec::new();
    if item.urgency == Urgency::Critical {
        context.push("需处理".to_owned());
    }
    if let Some(source) = source.filter(|s| *s != display_title) {
        context.push(source.to_owned());
    }
    if let Some(state) = item.task_state {
        context.push(state.label().into());
    }
    if item.occurrences > 1 {
        context.push(format!("更新 {} 次", item.occurrences - 1));
    }
    if let Some(status) = &item.island {
        let mut text = status.text.as_deref().unwrap_or_default().trim();
        if let Some(progress) = status.progress {
            let percent = format!("{:.0}%", progress * 100.);
            if let Some(prefix) = text.strip_suffix(&percent)
                && !prefix.ends_with(|c: char| c.is_ascii_digit() || c == '.')
            {
                text = prefix.trim_end_matches([' ', '·']);
            }
        }
        if !text.is_empty() && text != display_title && !context.iter().any(|s| s == text) {
            context.push(text.to_owned());
        }
    }
    (display_title.to_owned(), context.join(" · "))
}

pub fn toast_copy(item: &CardPayload) -> ToastCopy {
    let (title, context) = heading(item);
    ToastCopy {
        title,
        context,
        body: plain_text(&item.body_markdown),
    }
}
/// `occurrences` 是顶替次数，不是还能展开的堆叠。1 次没有可顶替的旧卡片。
pub fn replacement_label(occurrences: usize) -> Option<String> {
    match occurrences {
        0 | 1 => None,
        count => Some(format!("已顶替 {} 条", count - 1)),
    }
}

pub fn resolution_summary(resolution: &ActionResolution) -> String {
    let mut head = format!("已选：{}", resolution.label);
    if let Some(option) = &resolution.option {
        head.push_str(&format!(" → {}", option.label));
    }
    if let Some(comment) = &resolution.comment {
        head.push_str(&format!("（「{comment}」）"));
    }
    match &resolution.delivery {
        DeliveryState::Done => head,
        DeliveryState::Pending => format!("{head} · 发送中…"),
        DeliveryState::Failed { reason } => format!("{head} · 失败：{reason}"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StatusLine;

    #[::core::prelude::v1::test]
    fn plain_text_strips_markdown_noise() {
        assert_eq!(plain_text("**main** 已通过检查"), "main 已通过检查");
        assert_eq!(plain_text("## 标题\n- a\n- b"), "标题\n- a\n- b");
        assert_eq!(plain_text("```\nls -la\n```"), "ls -la");
        assert_eq!(plain_text("`code` and ~~gone~~"), "code and gone");
        assert_eq!(plain_text("   "), "");
    }

    #[::core::prelude::v1::test]
    fn plain_text_truncates_runaway_lines() {
        let long = "x".repeat(500);
        let out = plain_text(&long);
        assert_eq!(out.chars().count(), 241);
        assert!(out.ends_with('…'));
        // 代码块里的长行不截：日志要原样可读。
        assert_eq!(
            plain_text(&format!("```\n{long}\n```")).chars().count(),
            500
        );
    }

    #[::core::prelude::v1::test]
    fn body_blocks_split_code_from_text_and_keep_lines_verbatim() {
        use BodyBlock::{Code, Text};
        let blocks = body_blocks("## 标题\n正文 `code`\n```rust\nfn main() {\n\n}\n```\n- a");
        assert_eq!(
            blocks,
            vec![
                Text(vec!["标题".into(), "正文 code".into()]),
                Code(vec!["fn main() {".into(), "".into(), "}".into()]),
                Text(vec!["- a".into()]),
            ],
            "围栏行和语言标注不进内容，代码里的空行原样保留"
        );
        // 没闭合的围栏：后面全是代码。
        assert_eq!(
            body_blocks("a\n```\nb\nc"),
            vec![Text(vec!["a".into()]), Code(vec!["b".into(), "c".into()])]
        );
        // 空代码块也成块，展开视图才知道这里有一段（空的）代码。
        assert_eq!(body_blocks("```\n```"), vec![Code(vec![])]);
        assert!(body_blocks("").is_empty());
    }

    #[::core::prelude::v1::test]
    fn toast_preserves_emoji_and_shows_progress_once_without_icons() {
        let family = "👩‍👩‍👧‍👦";
        let mut item = CardPayload::minimal("同步完成 🎉");
        item.body_markdown = family.repeat(241);
        item.island = Some(StatusLine {
            icon: Some("rocket".into()),
            text: Some("同步 65%".into()),
            progress: Some(0.65),
        });
        let copy = toast_copy(&item);
        assert_eq!(copy.title, "同步完成 🎉");
        assert_eq!(copy.context, "同步");
        assert_eq!(copy.body, format!("{}…", family.repeat(240)));
        assert_eq!(plain_text(&family.repeat(60)), family.repeat(60));
        item.island.as_mut().unwrap().text = Some("剩余 165%".into());
        assert_eq!(toast_copy(&item).context, "剩余 165%");
    }

    #[::core::prelude::v1::test]
    fn toast_copy_prioritizes_title_source_and_plain_body() {
        let mut item = CardPayload::minimal("  构建失败  ");
        item.body_markdown = "**main** 未通过".into();
        item.group = Some("ci".into());
        item.tags = vec!["rust".into()];
        item.occurrences = 2;
        item.urgency = Urgency::Critical;

        let copy = toast_copy(&item);
        assert_eq!(copy.title, "构建失败");
        assert_eq!(copy.context, "需处理 · ci · 更新 1 次");
        assert_eq!(copy.body, "main 未通过");
    }

    #[::core::prelude::v1::test]
    fn empty_title_falls_back_without_repeating_the_group() {
        let mut item = CardPayload::minimal("   ");
        item.group = Some("mail".into());
        let copy = toast_copy(&item);
        assert_eq!(copy.title, "mail");
        assert!(copy.context.is_empty());
        assert!(copy.body.is_empty());
        assert_eq!(toast_copy(&CardPayload::minimal("")).title, "通知");
    }
}
