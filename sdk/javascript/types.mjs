import Decimal from 'decimal.js';
import { ProtocolError, exact } from './wire.mjs';

export function typed(value, schema) {
  const result = decode(value, schema);
  if (value !== null && Object.hasOwn(schema, 'minimum')) {
    const number = new Decimal(value.toString());
    if (number.lt(schema.minimum) || number.gt(schema.maximum)) throw new ProtocolError('value is outside its declared range');
  }
  return result;
}

function decode(value, schema) {
  switch (schema.type) {
    case 'enum':
      if (!schema.values.includes(value)) throw new ProtocolError('unknown enum value');
      return value;
    case 'nullable': return value === null ? null : typed(value, schema.value);
    case 'list':
      if (!Array.isArray(value)) throw new ProtocolError('expected list');
      for (let i = 0; i < value.length; i++) value[i] = typed(value[i], schema.value);
      return value;
    case 'record': {
      exact(value, Object.keys(schema.fields));
      for (const [name, field] of Object.entries(schema.fields)) value[name] = typed(value[name], field);
      return value;
    }
    case 'int64': case 'duration': case 'model_id': {
      if ((typeof value !== 'bigint' && !Number.isSafeInteger(value)) || BigInt(value) < -(1n << 63n) || BigInt(value) >= (1n << 63n)) throw new ProtocolError('expected signed 64-bit integer');
      return value;
    }
    case 'float64':
      if (JSON.isRawJSON(value)) value = Number(value.rawJSON);
      if ((typeof value !== 'number' && typeof value !== 'bigint') || !Number.isFinite(Number(value))) throw new ProtocolError('expected finite float');
      return Number(value);
    case 'bool':
      if (typeof value !== 'boolean') throw new ProtocolError('expected boolean');
      return value;
    case 'json': return value;
    case 'text': case 'id': case 'secret': case 'decimal': case 'uuid': case 'datetime': case 'date': case 'time':
      if (typeof value !== 'string') throw new ProtocolError('expected text');
      if (schema.type === 'decimal' && !/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(value)) throw new ProtocolError('invalid decimal');
      if (schema.type === 'uuid' && !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value)) throw new ProtocolError('invalid UUID');
      if (schema.type === 'date' && (!/^\d{4}-\d{2}-\d{2}$/.test(value) || Number.isNaN(Date.parse(`${value}T00:00:00Z`)))) throw new ProtocolError('invalid Date');
      if (schema.type === 'time' && !/^\d{2}:\d{2}:\d{2}(?:\.\d{3})?$/.test(value)) throw new ProtocolError('invalid Time');
      if (schema.type === 'datetime' && (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?(?:Z|[+-]\d{2}:\d{2})$/.test(value) || Number.isNaN(Date.parse(value)))) throw new ProtocolError('invalid DateTime');
      return value;
    default: throw new ProtocolError('unknown worker type');
  }
}
