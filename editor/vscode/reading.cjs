const vscode = require('vscode');
const path = require('node:path');
const { relations } = require('./graph.cjs');
const { uri, projectRoot } = require('./inspection.cjs');
const { openFlowPreview } = require('./dist/flow-preview.cjs');
const { description, command } = require('./hover.cjs');
const { workflow } = require('./workflow.cjs');

function registerReading(context, inspection, lookup) {
  const changed = new vscode.EventEmitter();
  const previews = new Map();
  async function verifyTarget(root, filename) {
    const index = await inspection.load(root);
    const file = index.files.find(file => file.path === filename)
      ?? index.documentation_files.find(file => file.path === filename);
    if (!file) throw new Error('目标不在当前源码或说明索引中。');
    return inspection.verify({ files: [file] }, 0, root);
  }
  context.subscriptions.push(changed, inspection.changed.event(() => {
    for (const uri of previews.values()) changed.fire(uri);
  }));
  context.subscriptions.push(vscode.workspace.onDidCloseTextDocument(document => {
    previews.delete(document.uri.toString());
  }));
  const provider = {
    onDidChange: changed.event,
    async provideTextDocumentContent(documentUri) {
      previews.set(documentUri.toString(), documentUri);
      const { root, name } = JSON.parse(documentUri.query);
      const index = await inspection.load(root);
      const symbols = index.symbols.filter(symbol => symbol.name === name || symbol.source_name === name);
      if (!symbols.length) throw new Error(`函数已不存在：${name}`);
      const lines = [`# ${name}`, ''];
      const details = [index.coverage, ''];
      const described = new Set();
      if (index.documentation_errors.length) lines.push('**说明校验未通过。** 详见“Dever”输出。', '');
      function link(site) {
        const file = index.files[site.file];
        const target = uri(index, site.file, root).with({ fragment: `L${site.start.line + 1},${site.start.character + 1}` });
        return `[${file.path}:${site.start.line + 1}](${target.toString()})`;
      }
      for (const symbol of symbols) {
        const detail = await description(inspection, index, symbol, root);
        if (detail && !described.has(detail.symbol)) {
          described.add(detail.symbol);
          const topic = detail.uri.with({ fragment: `L${detail.line + 1}` });
          lines.push(detail.markdown, '', `[主题说明](${topic.toString()})`, '');
        }
        for (const signature of symbol.signatures) details.push('```dever', signature, '```', '');
        for (const site of symbol.declarations) {
          await inspection.verify(index, site.file, root);
          details.push('## 定义', '', link(site), '');
        }
        for (const incoming of [true, false]) {
          details.push(incoming ? '## 谁调用它' : '## 它调用谁', '');
          const related = relations(index, symbol.id, incoming);
          if (!related.length) details.push('当前已检查源码中没有此类关系。', '');
          else details.push('| 函数 | 领域 | 关系 | 调用位置 | 定义 / 上下游 |', '| --- | --- | --- | --- | --- |');
          for (const relation of related) {
            for (const call of relation.calls) {
              await inspection.verify(index, call.site.file, root);
              const definitions = relation.symbol.declarations.map(link).join('、') || '内建操作';
              const chain = command('dever.showCalls', [root, relation.symbol.name]);
              details.push(`| ${relation.symbol.name} | ${relation.symbol.name.split('.').slice(0, 2).join('.')} | ${call.kind} | ${link(call.site)} | ${definitions} · [上下游](${chain}) |`);
            }
          }
          details.push('');
        }
      }
      if (!described.size) lines.push('尚未提供业务说明。', '');
      const selected = await inspection.load(root, name);
      for (const symbol of selected.symbols) for (const site of symbol.declarations) await inspection.verify(selected, site.file, root);
      const { diagram, labels } = workflow(selected, root);
      lines.push(diagram, '', '<details><summary>实现细节</summary>', '');
      if (labels.length) lines.push('## 节点原文', '', ...labels);
      lines.push(...details, '</details>', '');
      return lines.join('\n');
    }
  };
  context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider('dever-calls', provider));
  context.subscriptions.push(vscode.commands.registerCommand('dever.showCalls', async (root, name) => {
    try {
      if (!root || !name) {
        const editor = vscode.window.activeTextEditor;
        if (!editor) return;
        const state = await lookup(editor.document, editor.selection.active);
        if (!state) throw new Error('请先保存源码，再查看调用关系。');
        if (!state.symbols.length) throw new Error('请把光标放在函数或调用位置。');
        root = state.root;
        name = state.symbols[0].name;
      }
      const target = vscode.Uri.from({ scheme: 'dever-calls', path: '/calls.md', query: JSON.stringify({ root, name }) });
      await openFlowPreview(context, target, root, {
        name,
        changed: inspection.changed,
        verify: filename => verifyTarget(root, filename),
        read: name => provider.provideTextDocumentContent(target.with({ query: JSON.stringify({ root, name }) }))
      });
    } catch (error) { vscode.window.showErrorMessage(error.message); }
  }));
  context.subscriptions.push(vscode.commands.registerCommand('dever.previewDocumentation', async (root, name) => {
    try {
      const document = vscode.window.activeTextEditor?.document;
      if (!root || !name) {
        if (!document) return;
        const state = await lookup(document, vscode.window.activeTextEditor.selection.active);
        root = state?.root || await projectRoot(document);
        name = state?.symbols[0]?.name;
      }
      const index = await inspection.load(root);
      const symbol = index.symbols.find(value => value.name === name);
      const detail = symbol && await description(inspection, index, symbol, root);
      if (!detail) throw new Error('该符号尚未提供 doc/ 说明。');
      await vscode.commands.executeCommand('markdown.showPreviewToSide', detail.uri.with({ fragment: `L${detail.line + 1}` }));
    } catch (error) { vscode.window.showErrorMessage(error.message); }
  }));
  context.subscriptions.push(vscode.commands.registerCommand('dever.openDomainLinks', async (root, name) => {
    try {
      const document = vscode.window.activeTextEditor?.document;
      if (!root && !document) return;
      root ||= await projectRoot(document);
      const index = await inspection.load(root);
      const symbol = index.symbols.find(value => value.name === name);
      const source = symbol?.declarations[0];
      const filename = source ? index.files[source.file].path : document.uri.fsPath;
      const relative = path.relative(path.join(root, 'module'), filename).split(path.sep);
      if (relative.length < 3 || relative[0] === '..') {
        throw new Error('请在 module/<组件>/<领域>/ 内的源码中执行此命令。');
      }
      const target = vscode.Uri.file(path.join(root, 'module', ...relative.slice(0, 2), 'link.md'));
      await inspection.checkLinks(root);
      const panel = await openFlowPreview(context, target, root, undefined, filename => verifyTarget(root, filename));
      const changed = inspection.changed.event(() => panel.dispose());
      panel.onDidDispose(() => changed.dispose());
    } catch (error) {
      vscode.window.showErrorMessage(`${error.message} 可在项目根运行 dever inspect . --links 生成索引。`);
    }
  }));
}

module.exports = { registerReading };
