"""Dever Worker：直接使用编译器的 manifest，业务只提供异步处理函数。"""
import asyncio
import simplejson as json
from decimal import Decimal
import math
import re
import struct
import sys
import uuid
from contextlib import suppress
from typing import Any

VERSION = "dever-component-1"
MAX_BYTES = 16 * 1024 * 1024
MAX_DEPTH = 64
MAX_ELEMENTS = 65_536
CANCEL_GRACE = 1

class ProtocolError(Exception):
    pass

class BusinessError(Exception):
    def __init__(self, identity: str, payload: Any):
        super().__init__(identity)
        self.identity = identity
        self.payload = payload

def _typed(value: Any, schema: dict[str, Any]) -> Any:
    result = _value(value, schema)
    if value is not None and "minimum" in schema:
        number = Decimal(value)
        if not Decimal(schema["minimum"]) <= number <= Decimal(schema["maximum"]):
            raise ValueError("value is outside its declared range")
    return result


def _value(value: Any, schema: dict[str, Any]) -> Any:
    kind = schema["type"]
    if kind == "enum":
        if value not in schema["values"]:
            raise ValueError("unknown enum value")
        return value
    if kind == "nullable":
        return None if value is None else _typed(value, schema["value"])
    if kind == "list":
        if not isinstance(value, list):
            raise ValueError("expected list")
        for index, item in enumerate(value):
            value[index] = _typed(item, schema["value"])
        return value
    if kind == "record":
        fields = schema["fields"]
        if not isinstance(value, dict) or value.keys() != fields.keys():
            raise ValueError("missing or extra record fields")
        for name, field in fields.items():
            value[name] = _typed(value[name], field)
        return value
    if kind in ("int64", "duration", "model_id"):
        if type(value) is not int or not -(2**63) <= value < 2**63:
            raise ValueError("expected signed 64-bit integer")
    elif kind == "float64":
        if type(value) not in (int, float, Decimal) or not math.isfinite(value):
            raise ValueError("expected finite float")
        return float(value)
    elif kind == "bool":
        if type(value) is not bool:
            raise ValueError("expected boolean")
    elif kind == "json":
        pass  # 整帧边界统一检查 JSON 预算。
    elif kind in ("text", "id", "secret", "decimal", "uuid", "datetime", "date", "time"):
        if not isinstance(value, str):
            raise ValueError("expected text")
        if kind == "decimal" and not re.fullmatch(r"[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?", value):
            raise ValueError("invalid decimal")
        if kind == "uuid":
            if not re.fullmatch(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", value):
                raise ValueError("invalid UUID")
            uuid.UUID(value)
        if kind == "date":
            import datetime
            if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", value):
                raise ValueError("invalid Date")
            datetime.date.fromisoformat(value)
        if kind == "time":
            import datetime
            if not re.fullmatch(r"\d{2}:\d{2}:\d{2}(?:\.\d{3})?", value):
                raise ValueError("invalid Time")
            datetime.time.fromisoformat(value)
        if kind == "datetime":
            import datetime
            if not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?(?:Z|[+-]\d{2}:\d{2})", value):
                raise ValueError("invalid DateTime")
            datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
    else:
        raise ValueError("unknown worker type")
    return value


def _pairs(values: list[tuple[str, Any]]) -> dict[str, Any]:
    result = {}
    for key, value in values:
        if key in result:
            raise ProtocolError("duplicate JSON field")
        result[key] = value
    return result


def _reject_constant(_: str) -> None:
    raise ProtocolError("invalid JSON number")


def _bounded(value: Any, depth: int, budget: list[int]) -> None:
    if depth > MAX_DEPTH or (depth == MAX_DEPTH and isinstance(value, (dict, list))):
        raise ProtocolError("wire JSON exceeds depth limit")
    budget[0] -= 1
    if budget[0] < 0:
        raise ProtocolError("wire JSON exceeds element limit")
    if isinstance(value, dict):
        for child in value.values():
            _bounded(child, depth + 1, budget)
    elif isinstance(value, list):
        for child in value:
            _bounded(child, depth + 1, budget)
    elif isinstance(value, str):
        value.encode("utf-8")
    elif isinstance(value, Decimal) and not value.is_finite():
        raise ProtocolError("non-finite JSON number")
    elif isinstance(value, float) and not math.isfinite(value):
        raise ProtocolError("non-finite wire Float")


def _decode(body: bytes) -> dict[str, Any]:
    try:
        value = json.loads(body.decode("utf-8"), object_pairs_hook=_pairs,
                           parse_constant=_reject_constant, use_decimal=True)
    except (UnicodeError, ValueError, RecursionError) as error:
        raise ProtocolError("invalid component JSON") from error
    _bounded(value, 0, [MAX_ELEMENTS])
    if not isinstance(value, dict):
        raise ProtocolError("component message must be an object")
    return value


def _fields(message: dict[str, Any], names: set[str]) -> None:
    if message.keys() != names:
        raise ProtocolError("component message has missing or extra fields")


def _id(value: Any) -> int:
    if type(value) is not int or not 0 <= value <= 2**63 - 1:
        raise ProtocolError("invalid request id")
    return value


async def _read_frame(reader: asyncio.StreamReader) -> dict[str, Any]:
    try:
        size = struct.unpack(">I", await reader.readexactly(4))[0]
        if not 0 < size <= MAX_BYTES:
            raise ProtocolError("component frame exceeds byte limit")
        return _decode(await reader.readexactly(size))
    except asyncio.IncompleteReadError as error:
        raise ProtocolError("incomplete component frame") from error


def _write_frame(message: dict[str, Any]) -> None:
    try:
        body = json.dumps(message, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
    except (TypeError, ValueError) as error:
        raise ProtocolError("invalid handler response") from error
    _bounded(message, 0, [MAX_ELEMENTS])
    if not 0 < len(body) <= MAX_BYTES:
        raise ProtocolError("component frame exceeds byte limit")
    sys.__stdout__.buffer.write(struct.pack(">I", len(body)) + body)
    sys.__stdout__.buffer.flush()


async def _stop_handler(task: asyncio.Task) -> None:
    task.cancel()
    completed, _ = await asyncio.wait({task}, timeout=CANCEL_GRACE)
    if not completed:
        raise ProtocolError("component handler did not stop after cancellation")


class Worker:
    def __init__(self, manifest: dict, handlers: dict):
        if set(handlers) != set(manifest["operations"]):
            raise ValueError("handlers must cover the checked Port exactly")
        if any(not asyncio.iscoroutinefunction(handler) for handler in handlers.values()):
            raise ValueError("Worker handlers must be async")
        self.manifest = manifest
        self.handlers = handlers

    async def serve(self) -> None:
        loop = asyncio.get_running_loop()
        reader = asyncio.StreamReader()
        transport, _ = await loop.connect_read_pipe(
            lambda: asyncio.StreamReaderProtocol(reader), sys.stdin.buffer
        )
        try:
            await self._serve(reader)
        finally:
            transport.close()

    async def _serve(self, reader: asyncio.StreamReader) -> None:
        hello = await _read_frame(reader)
        _fields(hello, {"kind", "version", "port", "schema", "adapter", "capabilities", "operations", "setting"})
        setting = hello.pop("setting")
        expected = {name: self.manifest[name] for name in
                    ("port", "schema", "adapter", "capabilities", "operations")}
        expected.update(kind="hello", version=VERSION)
        if hello != expected:
            raise ProtocolError("handshake differs from the checked Port")
        if self.manifest["setting"] is None:
            if setting is not None:
                raise ProtocolError("unexpected setting")
        else:
            _typed(setting, self.manifest["setting"])
        expected["kind"] = "ready"
        _write_frame(expected)
        messages: asyncio.Queue = asyncio.Queue(maxsize=4)

        async def read_messages() -> None:
            while True:
                try:
                    message = await _read_frame(reader)
                except (OSError, ProtocolError) as error:
                    await messages.put(("fault", error))
                    return
                await messages.put(("frame", message))

        receiver = asyncio.create_task(read_messages())
        try:
            await self._dispatch(messages, setting)
        finally:
            receiver.cancel()
            with suppress(asyncio.CancelledError):
                await receiver

    async def _dispatch(self, messages: asyncio.Queue, setting: Any) -> None:
        loop = asyncio.get_running_loop()
        active_id: int | None = None
        active_task: asyncio.Task | None = None
        active_operation: str | None = None
        next_id = 1
        last_cancelled = False
        completions: set[asyncio.Task] = set()

        def on_done(task: asyncio.Task) -> None:
            try:
                task.exception()
            except asyncio.CancelledError:
                pass
            notification = loop.create_task(messages.put(("done", task)))
            completions.add(notification)
            notification.add_done_callback(completions.discard)

        try:
            while True:
                event, value = await messages.get()
                if event == "fault":
                    raise value
                if event == "done":
                    task = value
                    if task is active_task:
                        try:
                            payload = task.result()
                            _typed(payload, self.manifest["outputs"][active_operation])
                            _write_frame({"kind": "result", "id": active_id, "payload": payload})
                        except BusinessError as error:
                            if error.identity not in self.manifest["errors"]:
                                raise ProtocolError("undeclared business error identity") from error
                            _typed(error.payload, self.manifest["errors"][error.identity])
                            _write_frame({"kind": "error", "id": active_id, "error": error.identity, "payload": error.payload})
                        except asyncio.CancelledError as error:
                            raise ProtocolError("handler cancelled without a cancel request") from error
                        except Exception as error:
                            raise ProtocolError("component handler failed") from error
                        active_id, active_task, active_operation = None, None, None
                        last_cancelled = False
                    continue
                message = value
                kind = message.get("kind")
                if kind == "health":
                    _fields(message, {"kind", "id"})
                    if _id(message["id"]) != 0:
                        raise ProtocolError("invalid health id")
                    _write_frame(message)
                elif kind == "call":
                    _fields(message, {"kind", "id", "operation", "payload"})
                    request_id = _id(message["id"])
                    operation = message["operation"]
                    if request_id != next_id or active_task is not None or not isinstance(operation, str) or operation not in self.handlers:
                        raise ProtocolError("invalid component call")
                    next_id += 1
                    handler = self.handlers[operation]
                    try:
                        payload = _typed(message["payload"], self.manifest["inputs"][operation])
                    except Exception as error:
                        raise ProtocolError("invalid component payload") from error
                    async def invoke() -> Any:
                        return await handler(payload, setting)
                    active_id = request_id
                    active_operation = operation
                    active_task = loop.create_task(invoke())
                    active_task.add_done_callback(on_done)
                elif kind == "cancel":
                    _fields(message, {"kind", "id"})
                    request_id = _id(message["id"])
                    if request_id == 0:
                        raise ProtocolError("invalid cancel id")
                    if active_id == request_id and active_task is not None:
                        stopped_task = active_task
                        active_id, active_task, active_operation = None, None, None
                        await _stop_handler(stopped_task)
                        last_cancelled = True
                        _write_frame({"kind": "error", "id": request_id, "error": "dever.cancelled", "payload": None})
                    elif request_id != next_id - 1 or last_cancelled:
                        raise ProtocolError("unknown component cancel id")
                elif kind == "shutdown":
                    _fields(message, {"kind"})
                    if active_task is not None:
                        stopped_task = active_task
                        active_id, active_task = None, None
                        await _stop_handler(stopped_task)
                    _write_frame({"kind": "shutdown"})
                    return
                else:
                    raise ProtocolError("unknown component message")

        finally:
            if active_task is not None:
                active_task.remove_done_callback(on_done)
                await _stop_handler(active_task)
            for notification in completions:
                notification.cancel()
            await asyncio.gather(*completions, return_exceptions=True)


def main(worker: Worker) -> None:
    # Runner 负责取消并等待残余任务，异常原因沿 Python 原始链路写 stderr。
    asyncio.run(worker.serve())
