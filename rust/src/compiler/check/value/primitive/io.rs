//! I/O 操作绑定随包结果类型；资源和系统状态只在运行库持有。
use super::*;

impl Checker<'_> {
    pub(super) fn websocket(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        use StandardOp::*;
        use Type::*;
        let named = |name: &str| {
            Named(
                self.types
                    .named(name, span.source)
                    .expect("bundled WebSocket type"),
            )
        };
        let limits = named("dever.websocket.Limits");
        let message = named("dever.websocket.Message");
        let (operation, inputs, output) = match name {
            "dever.system.wsConnect" => (
                WsConnect,
                vec![Text, Int, Text, limits],
                named("dever.websocket.ConnectResult"),
            ),
            "dever.system.wsOpen" => (
                WsOpen,
                vec![Text, ClientTls, limits],
                named("dever.websocket.ConnectResult"),
            ),
            "dever.system.wsAccept" => (
                WsAccept,
                vec![HttpReply, limits],
                named("dever.websocket.ConnectResult"),
            ),
            "dever.system.wsSend" => (
                WsSend,
                vec![WebSocket, message],
                named("dever.io.WriteResult"),
            ),
            "dever.system.wsReceive" => (
                WsReceive,
                vec![WebSocket],
                named("dever.websocket.SystemReceiveResult"),
            ),
            "dever.system.wsMessages" => (
                WsMessages,
                vec![WebSocket],
                AsyncStream(Box::new(named("dever.websocket.MessageEvent"))),
            ),
            "dever.system.wsClose" => (
                WsClose,
                vec![WebSocket, Int, Text],
                named("dever.io.CloseResult"),
            ),
            _ => return Err(Diagnostic::new("C004", "unknown WebSocket primitive", span)),
        };
        self.primitive(
            Builtin::Standard(operation),
            arguments,
            inputs,
            output,
            span,
        )
    }

    pub(super) fn http_serve(
        &mut self,
        tls: bool,
        live: bool,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if arguments.len() != 3 + usize::from(tls) + usize::from(live) {
            return Err(Diagnostic::new(
                "C005",
                "HTTP serve argument count differs",
                span,
            ));
        }
        let edge = self.calls.by_span[&(self.caller, arguments[0].span)];
        let target = self.calls.edges[edge].target;
        let function = self.functions[target]
            .as_ref()
            .expect("checked HTTP handler");
        if function.effects.identity || function.effects.session || function.effects.request {
            return Err(Diagnostic::new(
                "C013",
                "raw HTTP handlers have no verified API identity or automatic request context",
                arguments[0].span,
            ));
        }
        if function.effects.blocking || function.effects.output {
            return Err(Diagnostic::new(
                "C013",
                "HTTP handlers cannot block the executor or write stdout",
                arguments[0].span,
            ));
        }
        let limits = self
            .types
            .named("dever.http.Limits", span.source)
            .expect("bundled HTTP limits");
        let result = self
            .types
            .named("dever.http.ServeResult", span.source)
            .expect("bundled HTTP serve result");
        let mut inputs = vec![Type::Listener, Type::Named(limits)];
        if live {
            inputs.push(Type::Named(
                self.types
                    .named("dever.http.LiveLimits", span.source)
                    .expect("bundled live limits"),
            ));
        }
        if tls {
            inputs.push(Type::ServerTls);
        }
        self.primitive(
            Builtin::Standard(StandardOp::HttpServe { target, tls, live }),
            &arguments[1..],
            inputs,
            Type::Named(result),
            span,
        )
    }

    pub(super) fn io(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        use StandardOp::*;
        use Type::*;
        let (operation, inputs, result) = match name {
            "dever.system.fileOpen" => (FileOpen, vec![Text], "OpenResult"),
            "dever.system.fileCreate" => (FileCreate, vec![Text], "OpenResult"),
            "dever.system.fileRead" => (FileRead, vec![File, Int], "SystemReadResult"),
            "dever.system.fileWrite" => (FileWrite, vec![File, Bytes], "WriteResult"),
            "dever.system.stdoutPrintln" => (StdoutPrintln, vec![Text], "WriteResult"),
            "dever.system.processArguments" => (ProcessArguments, vec![], "ArgumentsResult"),
            "dever.system.tlsClient" => (TlsClient, vec![Bytes], "ClientResult"),
            "dever.system.tlsServer" => (TlsServer, vec![Bytes, Bytes], "ServerResult"),
            "dever.system.httpClient" => {
                let limits = self
                    .types
                    .named("dever.http.Limits", span.source)
                    .expect("bundled HTTP limits");
                let pool = self
                    .types
                    .named("dever.http.PoolLimits", span.source)
                    .expect("bundled pool limits");
                (
                    StandardOp::HttpClient,
                    vec![Text, ClientTls, Named(limits), Named(pool)],
                    "ClientResult",
                )
            }
            "dever.system.httpCloseClient" => (
                HttpCloseClient,
                vec![Type::HttpClient],
                "dever.io.CloseResult",
            ),
            "dever.system.httpSend"
            | "dever.system.httpRequest"
            | "dever.system.httpOpen"
            | "dever.system.httpOpenStream" => {
                let streaming = name.ends_with("httpOpenStream");
                let request = self
                    .types
                    .named(
                        if streaming {
                            "dever.http.StreamRequest"
                        } else {
                            "dever.http.Request"
                        },
                        span.source,
                    )
                    .expect("bundled HTTP request");
                let limits = self
                    .types
                    .named("dever.http.Limits", span.source)
                    .expect("bundled HTTP limits");
                if !name.ends_with("httpSend") {
                    (
                        if streaming {
                            HttpOpenStream
                        } else if name.ends_with("httpOpen") {
                            HttpOpen
                        } else {
                            HttpRequest
                        },
                        vec![Type::HttpClient, Named(request)],
                        if streaming || name.ends_with("httpOpen") {
                            "StreamResponseResult"
                        } else {
                            "ResponseResult"
                        },
                    )
                } else {
                    (
                        HttpSend,
                        vec![Text, Int, Named(request), Named(limits)],
                        "ResponseResult",
                    )
                }
            }
            "dever.system.httpRespond" => (
                HttpRespond,
                vec![
                    HttpReply,
                    Named(
                        self.types
                            .named("dever.http.Response", span.source)
                            .expect("bundled response"),
                    ),
                ],
                "dever.io.WriteResult",
            ),
            "dever.system.httpStart" | "dever.system.sseStart" => {
                let headers = List(Box::new(Named(
                    self.types
                        .named("dever.http.Header", span.source)
                        .expect("bundled header"),
                )));
                if name.ends_with("sseStart") {
                    (SseStart, vec![HttpReply, headers], "dever.io.WriteResult")
                } else {
                    (
                        HttpStart,
                        vec![HttpReply, Int, headers],
                        "dever.io.WriteResult",
                    )
                }
            }
            "dever.system.httpWrite" => (HttpWrite, vec![HttpReply, Bytes], "dever.io.WriteResult"),
            "dever.system.httpFinish" => (HttpFinish, vec![HttpReply], "dever.io.WriteResult"),
            "dever.system.sseSend" => (
                SseSend,
                vec![
                    HttpReply,
                    Named(
                        self.types
                            .named("dever.sse.Event", span.source)
                            .expect("bundled SSE event"),
                    ),
                ],
                "dever.io.WriteResult",
            ),
            "dever.system.fileChunks" => (FileChunks, vec![File, Int], "ReadStreamResult"),
            "dever.system.fileClose" => (FileClose, vec![File], "CloseResult"),
            "dever.system.tcpConnect" => (TcpConnect, vec![Text, Int], "ConnectResult"),
            "dever.system.tcpConnectTimeout" => {
                (TcpConnectTimeout, vec![Text, Int, Int], "ConnectResult")
            }
            "dever.system.tcpListen" => (TcpListen, vec![Text, Int], "ListenResult"),
            "dever.system.tcpAccept" => (TcpAccept, vec![Listener], "ConnectResult"),
            "dever.system.tcpPort" => (TcpPort, vec![Listener], "PortResult"),
            "dever.system.tcpRead" => (TcpRead, vec![Socket, Int], "dever.io.SystemReadResult"),
            "dever.system.tcpWrite" => (TcpWrite, vec![Socket, Bytes], "dever.io.WriteResult"),
            "dever.system.tcpTimeout" => (TcpTimeout, vec![Socket, Int], "dever.io.WriteResult"),
            "dever.system.tcpClose" => (TcpClose, vec![Socket], "dever.io.CloseResult"),
            "dever.system.tcpCloseListener" => {
                (TcpCloseListener, vec![Listener], "dever.io.CloseResult")
            }
            "dever.system.tcpChunks" => (TcpChunks, vec![Socket, Int], "ReadStreamResult"),
            "dever.system.tcpConnections" => (TcpConnections, vec![Listener], "ConnectResult"),
            _ => return Err(Diagnostic::new("C004", "unknown I/O primitive", span)),
        };
        let kind = Named(
            self.types
                .named(result, span.source)
                .expect("bundled I/O result"),
        );
        let kind = if operation == TcpConnections {
            AsyncStream(Box::new(kind))
        } else {
            kind
        };
        self.primitive(Builtin::Standard(operation), arguments, inputs, kind, span)
    }
}
