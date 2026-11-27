// 只转换 Ollama 协议；选工具、执行工具和推进轮次都在 Dever 中。
const tools = ['Add', 'Multiply'].map(name => ({
  type: 'function',
  function: {
    name,
    description: name === 'Add' ? '计算两个整数的和' : '计算两个整数的乘积',
    parameters: {
      type: 'object',
      properties: {
        a: { type: 'integer' },
        b: { type: 'integer' }
      },
      required: ['a', 'b'],
      additionalProperties: false
    }
  }
}));

function toMessage(message) {
  const output = { role: message.role, content: message.content };
  if (message.calls.length > 0) {
    output.tool_calls = message.calls.map(call => ({ function: call }));
  }
  if (message.tool_name !== null) output.tool_name = message.tool_name;
  return output;
}

export async function chat(payload, setting, signal) {
  const response = await fetch(setting.endpoint, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      model: setting.model,
      messages: payload.messages.map(toMessage),
      tools,
      stream: false
    }),
    signal: AbortSignal.any([signal, AbortSignal.timeout(setting.timeout_ms)])
  });
  if (!response.ok) throw new Error(`Ollama HTTP ${response.status}`);
  const { message } = await response.json();
  // tool_calls 在普通回答中可省略，这是协议定义的缺省，不是失败兜底。
  const calls = message.tool_calls === undefined ? [] : message.tool_calls;
  return {
    turn: {
      content: message.content,
      calls: calls.map(({ function: call }) => ({
        name: call.name,
        arguments: call.arguments
      }))
    }
  };
}
