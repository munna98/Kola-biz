export interface RenderedTemplateItem {
  template_id: string;
  template_name: string;
  template_format: string;
  html: string;
}

/**
 * Combines one or more rendered HTML documents into a single printable HTML document.
 * When there is only 1 item, returns its HTML unmodified.
 * When there are 2+ items, isolates each document in its own Shadow DOM so their
 * styles never collide, while preserving page breaks between documents.
 */
export function combineRenderedBundle(items: RenderedTemplateItem[]): string {
  if (items.length === 0) return '';
  if (items.length === 1) return items[0].html;

  const imports: string[] = [];
  const pageRules: string[] = [];
  const docSections: string[] = [];

  items.forEach((item) => {
    const headMatch = item.html.match(/<head[^>]*>([\s\S]*?)<\/head>/i);
    const headInner = headMatch ? headMatch[1] : '';
    const headStyles = [...headInner.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/gi)]
      .map((m) => m[1])
      .join('\n');

    let css = headStyles;

    // Extract @import rules to top-level document <style>
    css = css.replace(/@import\s+[^;]+;/gi, (match) => {
      if (!imports.includes(match)) imports.push(match);
      return '';
    });

    // Extract @page rules to top-level document <style>
    css = css.replace(/@page\s*\{[\s\S]*?\}/gi, (match) => {
      if (pageRules.length === 0) pageRules.push(match);
      return '';
    });

    // Map :root -> :host and body -> .print-doc-root inside the shadow root
    css = css.replace(/:root\b/g, ':host').replace(/\bbody\b(?=\s*\{)/gi, '.print-doc-root');
    // Slightly reduce min-height in bundled print so 275mm wrappers never spill 1px onto a blank page
    css += `\n@media print { .invoice-wrapper { min-height: 260mm !important; } }\n`;

    const bodyMatch = item.html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
    const bodyInner = bodyMatch ? bodyMatch[1] : item.html;

    docSections.push(`<div class="print-bundle-doc">
  <template shadowrootmode="open">
    <style>${css}</style>
    <div class="print-doc-root">${bodyInner}</div>
  </template>
</div>`);
  });

  return `<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8" />
<style>
${imports.join('\n')}
${pageRules.join('\n')}
body {
  margin: 0;
  padding: 0;
  background: #fff;
}
.print-bundle-doc {
  display: block;
}
.print-bundle-doc:not(:last-child) {
  page-break-after: always;
  break-after: page;
}
@media screen {
  .print-bundle-doc + .print-bundle-doc {
    margin-top: 24px;
    padding-top: 24px;
    border-top: 2px dashed #cbd5e1;
  }
}
</style>
</head>
<body>
${docSections.join('\n')}
<script>
  document.querySelectorAll('template[shadowrootmode]').forEach(function (tpl) {
    var parent = tpl.parentElement;
    if (parent && !parent.shadowRoot) {
      var shadow = parent.attachShadow({ mode: 'open' });
      shadow.appendChild(tpl.content.cloneNode(true));
      tpl.remove();
    }
  });
</script>
</body>
</html>`;
}
