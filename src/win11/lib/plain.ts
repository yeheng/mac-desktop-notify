/**
 * Markdown → 纯文本。Windows toast/通知条目的正文是纯文本语义
 * （Windows 不渲染 Markdown）：复用 markdown.ts 的 segments 切分
 * （围栏定义只有一份），行内标记剥掉，代码块整体丢弃
 * （与 Swift MarkdownPreview 的语义一致，标记永不泄漏）。
 */
import { segments } from "@/lib/markdown";

export function plainText(body: string): string {
  const parts: string[] = [];
  for (const seg of segments(body)) {
    switch (seg.kind) {
      case "prose":
        parts.push(seg.lines.map(stripInline).join("\n"));
        break;
      case "heading":
        parts.push(stripInline(seg.text));
        break;
      case "list":
        parts.push(
          seg.items.map((t) => `• ${stripInline(t)}`).join("\n"),
        );
        break;
      case "code":
        break;
    }
  }
  return parts.join("\n");
}

function stripInline(s: string): string {
  return s
    .replace(/\[([^\]]+)\]\([^)\s]+\)/g, "$1") // [label](url) → label
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/(^|[^*])\*([^*]+)\*(?!\*)/g, "$1$2")
    .replace(/~~([^~]+)~~/g, "$1");
}
