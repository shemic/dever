import fs from 'node:fs';
import { pathToFileURL } from 'node:url';
const { Worker, BusinessError, main } = await import(pathToFileURL(process.argv[3] + '/dever_component.mjs'));

async function echo(value) { return { out: value.value, name: value.label }; }
async function fail() { throw new BusinessError('demo.service.port.Error.Rejected', { message: 'business rejection' }); }
async function invalid() { return { out: 200 }; }
async function hang(value, setting, signal) {
  fs.writeFileSync(setting.marker, '');
  try {
    await new Promise((resolve, reject) => signal.addEventListener('abort', () => reject(signal.reason), { once: true }));
  } finally { fs.writeFileSync(setting.marker + '.stopped', ''); }
}

async function raw(value) { return { out: value.value }; }
async function floating(value) { return { out: value.value + 0.25 }; }
async function tool(value) { return { out: value.value }; }
const manifest = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
await main(new Worker(manifest, { echo, fail, hang, invalid, raw, floating, tool }));
