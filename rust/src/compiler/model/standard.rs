//! 标准操作及其网络效果；运行实现不参与语言层类型分析。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandardOp {
    UploadPut,
    StageBytes,
    UploadClose,
    FileOpen,
    FileCreate,
    FileRead,
    FileWrite,
    StdoutPrintln,
    ProcessArguments,
    TlsSystem,
    TlsClient,
    TlsServer,
    HttpSend,
    HttpClient,
    HttpRequest,
    HttpOpen,
    HttpOpenStream,
    HttpCloseClient,
    HttpServe {
        target: usize,
        tls: bool,
        live: bool,
    },
    HttpRespond,
    HttpStart,
    HttpWrite,
    HttpFinish,
    SseStart,
    SseSend,
    WsConnect,
    WsOpen,
    WsAccept,
    WsSend,
    WsReceive,
    WsMessages,
    WsClose,
    TcpConnect,
    TcpConnectTimeout,
    TcpListen,
    TcpAccept,
    TcpPort,
    TcpRead,
    TcpWrite,
    TcpTimeout,
    TcpClose,
    TcpCloseListener,
    TcpChunks,
    TcpConnections,
    FileClose,
    FileChunks,
    Token,
    PasswordHash,
    PasswordVerify,
    Sha256,
    HmacSha256,
    ConstantTimeEq,
    IdFromText,
    IdToText,
    UuidParse,
    UuidToText,
    TextTrim,
    TextLower,
    TextUpper,
    TextCodepoint,
    TextFromCodepoint,
    TextAt,
    TextSlice,
    TextIndexOf,
    TextContains,
    TextStartsWith,
    TextEndsWith,
    TextSplit,
    TextReplace,
    TextIsEmpty,
    TextJoin,
    IntParse,
    IntToText,
    FloatFromInt,
    FloatParse,
    FloatToText,
    DecimalRound,
    DecimalParse,
    DecimalToText,
    DecimalFromInt,
    FloatSqrt,
    FloatSin,
    FloatCos,
    FloatLog,
    FloatPow,
    FloatIsNan,
    FloatIsFinite,
    FloatIsInfinite,
}

impl StandardOp {
    pub fn network(self) -> bool {
        self == Self::WsMessages
            || matches!(
                self,
                Self::HttpSend
                    | Self::HttpClient
                    | Self::HttpRequest
                    | Self::HttpOpen
                    | Self::HttpOpenStream
                    | Self::HttpCloseClient
                    | Self::HttpServe { .. }
                    | Self::HttpRespond
                    | Self::HttpStart
                    | Self::HttpWrite
                    | Self::HttpFinish
                    | Self::SseStart
                    | Self::SseSend
                    | Self::WsConnect
                    | Self::WsOpen
                    | Self::WsAccept
                    | Self::WsSend
                    | Self::WsReceive
                    | Self::WsClose
                    | Self::TcpConnect
                    | Self::TcpConnectTimeout
                    | Self::TcpListen
                    | Self::TcpAccept
                    | Self::TcpPort
                    | Self::TcpRead
                    | Self::TcpWrite
                    | Self::TcpTimeout
                    | Self::TcpClose
                    | Self::TcpCloseListener
                    | Self::TcpChunks
                    | Self::TcpConnections
            )
    }

    pub fn network_suspends(self) -> bool {
        matches!(
            self,
            Self::HttpSend
                | Self::HttpClient
                | Self::HttpRequest
                | Self::HttpOpen
                | Self::HttpOpenStream
                | Self::HttpCloseClient
                | Self::HttpServe { .. }
                | Self::HttpRespond
                | Self::HttpStart
                | Self::HttpWrite
                | Self::HttpFinish
                | Self::SseStart
                | Self::SseSend
                | Self::WsConnect
                | Self::WsOpen
                | Self::WsAccept
                | Self::WsSend
                | Self::WsReceive
                | Self::WsClose
                | Self::TcpConnect
                | Self::TcpConnectTimeout
                | Self::TcpListen
                | Self::TcpAccept
                | Self::TcpRead
                | Self::TcpWrite
        )
    }
}
