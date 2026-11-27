(() => {
const mermaid = globalThis.mermaid;
const vscode = acquireVsCodeApi();
mermaid.initialize({ startOnLoad: false, securityLevel: 'loose', theme: document.body.classList.contains('vscode-dark') ? 'dark' : 'default', flowchart: { htmlLabels: false } });
let sequence = 0;
let request = 0;
const pending = new Map();
// Mermaid 维护全局图状态；串行渲染，避免展开多个调用时争用临时节点。
let rendering = Promise.resolve();
function render(root) {
  rendering = rendering.then(async () => {
    for (const code of root.querySelectorAll('pre > code.language-mermaid')) {
      try {
        const { svg } = await mermaid.render('dever-flow-' + sequence++, code.textContent);
        const container = document.createElement('div');
        container.className = 'dever-flow';
        container.innerHTML = svg;
        code.parentElement.replaceWith(container);
      } catch (error) {
        const message = document.createElement('p');
        message.className = 'dever-flow-error';
        message.textContent = '流程图渲染失败：' + error.message;
        code.parentElement.before(message);
      }
      await new Promise(resolve => setTimeout(resolve, 0));
    }
  });
  return rendering;
}
window.addEventListener('message', event => {
  const message = event.data;
  const target = pending.get(message.request);
  if (!target) return;
  if (message.type === 'expanded') {
    target.innerHTML = message.html;
    pending.delete(message.request);
    render(target);
  } else if (message.type === 'expandError') {
    target.textContent = message.message;
    pending.delete(message.request);
  }
});
document.addEventListener('click', event => {
  const link = event.target.closest('a');
  if (!link) return;
  const href = link.getAttribute('href') || link.getAttribute('xlink:href');
  if (!href) return;
  event.preventDefault();
  if (href.startsWith('#')) document.getElementById(decodeURIComponent(href.slice(1)))?.scrollIntoView();
  else if (href.startsWith('command:dever.expandFlow?')) {
    const details = document.createElement('details');
    details.open = true;
    const summary = document.createElement('summary');
    summary.textContent = link.textContent;
    const body = document.createElement('div');
    body.textContent = '正在读取已检查的子流程…';
    details.append(summary, body);
    link.replaceWith(details);
    pending.set(++request, body);
    vscode.postMessage({ type: 'expand', href, request });
  } else vscode.postMessage({ type: 'open', href });
});
render(document).then(() => {
  document.getElementById(document.body.dataset.anchor)?.scrollIntoView();
  document.body.dataset.rendered = 'true';
});
})();
