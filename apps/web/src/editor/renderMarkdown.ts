/**
 * Markdown to HTML for the preview pane.
 *
 * Notes come from other people through sync, so their HTML is untrusted.
 * DOMPurify strips scripts, event handlers (onerror=...), javascript: URLs and
 * similar before the result reaches {@html}.
 */
import { marked } from 'marked';
import DOMPurify from 'dompurify';

export function renderMarkdown(markdown: string): string {
  const html = marked.parse(markdown, { async: false }) as string;
  return DOMPurify.sanitize(html, {
    // Embedded frames and forms can still phone home or phish; leave them out for now.
    FORBID_TAGS: ['iframe', 'frame', 'object', 'embed', 'form', 'style'],
  });
}
