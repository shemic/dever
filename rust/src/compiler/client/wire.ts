// 由 Dever HTTP 合同生成。要求原生 JSON.rawJSON 和 JSON.parse source；不降级数值精度。
export type Int = number | bigint;
export type RawJson = { readonly rawJSON: string };
export type Json = null | boolean | string | number | bigint | RawJson | Json[] | { [key: string]: Json };
export type Options = Omit<RequestInit, 'method' | 'body'>;
type Schema = 'int' | 'float' | 'value' | number | [Schema] | { [key: string]: Schema };
const exactJSON = JSON as typeof JSON & {
  rawJSON(source: string): RawJson;
  isRawJSON(value: unknown): value is RawJson;
};
export const rawJson = (source: string): RawJson => exactJSON.rawJSON(source);
export class ApiError extends Error {
  readonly status: number;
  readonly code: number;
  constructor(status: number, code: number, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

function encode(value: unknown): string {
  return JSON.stringify(value, (_key, item) => {
    if (typeof item === 'bigint') return rawJson(item.toString());
    if (typeof item === 'number' && !Number.isFinite(item)) throw new TypeError('non-finite JSON number');
    return item;
  });
}

function decode(value: any, schema: Schema): any {
  if (value === null) return null;
  if (typeof schema === 'number') return decode(value, types[schema]);
  if (schema === 'value') return value;
  if (schema === 'float') return Number(value.rawJSON);
  if (schema === 'int') {
    const integer = BigInt(value.rawJSON);
    const number = Number(integer);
    return Number.isSafeInteger(number) ? number : integer;
  }
  if (Array.isArray(schema)) return value.map((item: unknown) => decode(item, schema[0]));
  return Object.fromEntries(Object.entries(schema).map(([key, shape]) => [key, decode(value[key], shape)]));
}

function requester(base: string, defaults: Options) {
  // 数字原文由标准 JSON 解析器提供，不在客户端自写 JSON 扫描器。
  if (typeof exactJSON.rawJSON !== 'function') throw new Error('client requires JSON.rawJSON');
  return async (method: string, path: string, input: Record<string, unknown>, schema: Schema, id: string | null, upload: string | null, options: Options = {}): Promise<unknown> => {
    const fields = { ...input };
    if (id !== null) {
      path += '/' + encodeURIComponent(String(fields[id]));
      delete fields[id];
    }
    const url = new URL(path, base);
    const headers = new Headers(defaults.headers);
    new Headers(options.headers).forEach((value, key) => headers.set(key, value));
    let body: BodyInit | undefined;
    if (upload !== null) {
      const form = new FormData();
      for (const [name, value] of Object.entries(fields)) {
        if (value !== undefined && value !== null) form.append(name, name === upload ? value as Blob : String(value));
      }
      headers.delete('Content-Type');
      body = form;
    } else if (method === 'GET' || method === 'DELETE') {
      for (const [name, value] of Object.entries(fields)) {
        if (value !== undefined && value !== null) url.searchParams.set(name, String(value));
      }
    } else {
      headers.set('Content-Type', 'application/json');
      body = encode(fields);
    }
    const response = await fetch(url, { ...defaults, ...options, method, headers, body });
    const envelope = JSON.parse(await response.text(), function (_key: string, value: unknown, context?: { source: string }) {
      if (typeof value !== 'number') return value;
      if (!context) throw new Error('client requires JSON.parse source');
      return rawJson(context.source);
    });
    const code = Number(envelope.code.rawJSON);
    if (!response.ok || code !== 0) throw new ApiError(response.status, code, envelope.message);
    return decode(envelope.data, schema);
  };
}
