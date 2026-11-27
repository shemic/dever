//! 效果描述实际发生的操作；失败集合独立保留，不把业务失败误当作 I/O。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOp {
    Site,
    RequestId,
    Method,
    Path,
    ClientAddress,
    Header,
    SetHeader,
    Cookie,
    SecretCookie,
    SetCookie,
    SetSecretCookie,
}
impl RequestOp {
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::SetHeader | Self::SetCookie | Self::SetSecretCookie
        )
    }
    pub fn fallible(self) -> bool {
        matches!(self, Self::Header | Self::Cookie | Self::SecretCookie) || self.writes()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityOp {
    Id,
    Session,
    User(usize),
    Tenant(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionOp {
    Issue,
    IssueCookie,
    ClearCookie,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthOp {
    Permissions,
    CurrentPermissions,
    Roles,
    Role,
    UserRoles,
    HasProtectedRoles,
    SaveRole,
    GrantRole,
    RevokeRole,
    DisableRole,
    DeleteRole,
    RegisterCapability,
    RemoveCapability,
}
impl AuthOp {
    pub fn user_argument(self) -> bool {
        matches!(
            self,
            Self::UserRoles | Self::HasProtectedRoles | Self::GrantRole | Self::RevokeRole
        )
    }
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::SaveRole
                | Self::GrantRole
                | Self::RevokeRole
                | Self::DisableRole
                | Self::DeleteRole
                | Self::RegisterCapability
                | Self::RemoveCapability
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub request: bool,
    pub response_headers: bool,
    pub identity: bool,
    pub session: bool,
    pub cookie: bool,
    pub authorization: bool,
    pub authorization_write: bool,
    pub entry_namespace: bool,
    pub database: bool,
    pub concurrent_database: bool,
    pub database_write: bool,
    pub staged_files: bool,
    pub wait: bool,
    pub clock: bool,
    pub random: bool,
    pub file: bool,
    pub output: bool,
    pub process: bool,
    pub network: bool,
    pub channel: bool,
    pub stream: bool,
    pub blocking: bool,
    pub tasks: bool,
    pub suspends: bool,
}

impl Effects {
    pub fn scope(self) -> bool {
        self.tasks || self.database
    }
    pub fn transaction_safe(mut self) -> bool {
        self.request = false;
        self.response_headers = false;
        self.identity = false;
        self.session = false;
        self.authorization = false;
        self.clock = false;
        if self.database {
            self.suspends = false;
        }
        self.database = false;
        self.database_write = false;
        !self.concurrent_database && self.pure()
    }
    pub fn pure(self) -> bool {
        !self.request
            && !self.identity
            && !self.session
            && !self.authorization
            && !self.database
            && !self.wait
            && !self.clock
            && !self.random
            && !self.file
            && !self.output
            && !self.process
            && !self.network
            && !self.channel
            && !self.stream
            && !self.blocking
            && !self.suspends
            && !self.tasks
    }

    pub fn include(&mut self, other: Self) {
        self.request |= other.request;
        self.response_headers |= other.response_headers;
        self.identity |= other.identity;
        self.session |= other.session;
        self.cookie |= other.cookie;
        self.authorization |= other.authorization;
        self.authorization_write |= other.authorization_write;
        self.entry_namespace |= other.entry_namespace;
        self.database |= other.database;
        self.concurrent_database |= other.concurrent_database;
        self.database_write |= other.database_write;
        self.staged_files |= other.staged_files;
        self.wait |= other.wait;
        self.clock |= other.clock;
        self.random |= other.random;
        self.file |= other.file;
        self.output |= other.output;
        self.process |= other.process;
        self.network |= other.network;
        self.channel |= other.channel;
        self.stream |= other.stream;
        self.blocking |= other.blocking;
        self.tasks |= other.tasks;
        self.suspends |= other.suspends;
    }
}

impl Expression {
    /// 只读取当前调用的摘要；参数和其他子表达式由检查器逐个验证。
    pub fn effects(&self, functions: &[Option<Function>]) -> Effects {
        if let ExpressionKind::Builtin(Builtin::Standard(operation), _) = &self.kind
            && operation.network()
        {
            let mut inherited = Effects::default();
            if let StandardOp::HttpServe { target, .. } = operation {
                inherited = functions[*target]
                    .as_ref()
                    .expect("checked HTTP handler")
                    .effects;
            }
            return Effects {
                network: true,
                suspends: operation.network_suspends(),
                tasks: matches!(
                    operation,
                    StandardOp::TcpConnect
                        | StandardOp::TcpListen
                        | StandardOp::HttpClient
                        | StandardOp::WsConnect
                        | StandardOp::WsOpen
                        | StandardOp::HttpServe { .. }
                ),
                stream: inherited.stream
                    || matches!(
                        operation,
                        StandardOp::WsMessages
                            | StandardOp::TcpChunks
                            | StandardOp::TcpConnections
                            | StandardOp::HttpOpen
                            | StandardOp::HttpOpenStream
                    ),
                ..inherited
            };
        }
        match &self.kind {
            ExpressionKind::Builtin(Builtin::Test(TestOp::DrainJobs(true)), _) => Effects {
                database: true,
                tasks: true,
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Standard(StandardOp::StageBytes), _) => Effects {
                database: true,
                database_write: true,
                staged_files: true,
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Test(TestOp::AdvanceClock), _) => Effects {
                clock: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Request(operation), _) => Effects {
                request: true,
                response_headers: operation.writes(),
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Session(operation), _) => Effects {
                session: true,
                cookie: *operation != SessionOp::Issue,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Authorization(operation), _) => Effects {
                identity: true,
                authorization: true,
                authorization_write: operation.writes(),
                entry_namespace: matches!(
                    operation,
                    AuthOp::RegisterCapability | AuthOp::RemoveCapability
                ),
                database: true,
                database_write: operation.writes(),
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Identity(_), _) => Effects {
                identity: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Command { .. } | Builtin::Worker { .. }, _) => {
                Effects {
                    process: true,
                    tasks: true,
                    suspends: true,
                    ..Effects::default()
                }
            }
            ExpressionKind::Builtin(Builtin::JobStates { system, .. }, _) => Effects {
                identity: !system,
                database: true,
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Enqueue { .. }, _) => Effects {
                database: true,
                database_write: true,
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Database { operation, .. }, _) => Effects {
                database: true,
                stream: *operation == DatabaseOp::Stream,
                wait: *operation == DatabaseOp::WaitChange,
                database_write: matches!(
                    operation,
                    DatabaseOp::Sql { write: true, .. }
                        | DatabaseOp::NotifyChange
                        | DatabaseOp::Create
                        | DatabaseOp::CreateMany
                        | DatabaseOp::Upsert(_)
                        | DatabaseOp::Update(_)
                        | DatabaseOp::UpdateOne
                        | DatabaseOp::Delete(_)
                ),
                suspends: true,
                ..Effects::default()
            },
            ExpressionKind::Call(target, _) => {
                functions[*target].as_ref().expect("checked callee").effects
            }
            ExpressionKind::Builtin(Builtin::Clock(operation), _) => Effects {
                clock: true,
                wait: *operation == ClockOp::Sleep,
                suspends: *operation == ClockOp::Sleep,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Task(operation), arguments) => {
                // 调度交接只隔离同步阻塞，不抹去网络、输出等真实效果。
                let mut effects = Effects::default();
                if let TaskOp::Run(target) = operation {
                    effects.include(functions[*target].as_ref().unwrap().effects);
                } else {
                    for target in operation.targets(arguments) {
                        effects.include(functions[target].as_ref().unwrap().effects);
                    }
                }
                Effects {
                    tasks: true,
                    suspends: true,
                    blocking: false,
                    ..effects
                }
            }
            ExpressionKind::Builtin(Builtin::Channel(operation), _) => Effects {
                channel: true,
                suspends: matches!(operation, ChannelOp::Send | ChannelOp::Receive),
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Stream(operation), _) => Effects {
                stream: true,
                clock: *operation == StreamOp::Ticks,
                ..Effects::default()
            },
            ExpressionKind::Builtin(
                Builtin::Standard(
                    operation @ (StandardOp::Token
                    | StandardOp::PasswordHash
                    | StandardOp::PasswordVerify),
                ),
                _,
            ) => Effects {
                random: matches!(operation, StandardOp::Token | StandardOp::PasswordHash),
                blocking: matches!(
                    operation,
                    StandardOp::PasswordHash | StandardOp::PasswordVerify
                ),
                ..Effects::default()
            },
            ExpressionKind::Builtin(
                Builtin::Standard(
                    operation @ (StandardOp::FileOpen
                    | StandardOp::FileCreate
                    | StandardOp::FileRead
                    | StandardOp::FileWrite
                    | StandardOp::FileClose
                    | StandardOp::FileChunks),
                ),
                _,
            ) => Effects {
                file: true,
                blocking: true,
                stream: *operation == StandardOp::FileChunks,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Standard(StandardOp::StdoutPrintln), _) => Effects {
                output: true,
                blocking: true,
                ..Effects::default()
            },
            ExpressionKind::Builtin(Builtin::Standard(StandardOp::ProcessArguments), _) => {
                Effects {
                    process: true,
                    ..Effects::default()
                }
            }
            ExpressionKind::Builtin(
                Builtin::Standard(operation @ (StandardOp::UploadPut | StandardOp::UploadClose)),
                _,
            ) => Effects {
                file: true,
                tasks: *operation == StandardOp::UploadPut,
                suspends: *operation == StandardOp::UploadPut,
                ..Effects::default()
            },
            _ => Effects::default(),
        }
    }
}
