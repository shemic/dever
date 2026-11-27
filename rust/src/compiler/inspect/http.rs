//! 自动入口图只展示已经生成的协议、认证和事务边界，不推断对象 owner。
use super::*;
pub(super) fn append(project: &Project, program: &Analysis, index: &mut Index) {
    let first = index
        .symbols
        .iter()
        .map(|s| s.id)
        .max()
        .map_or(0, |id| id + 1);
    for (offset, entry) in program.http.iter().enumerate() {
        let id = first + offset;
        let name = entry_name(entry);
        let source = project
            .declarations
            .iter()
            .find(|d| d.span() == entry.span)
            .unwrap();
        index.symbols.push(Symbol {
            id,
            name: name.clone(),
            source_name: name,
            kind: "http",
            declarations: vec![location(&project.sources, entry.span)],
            signatures: vec![super::super::format::definitions([source])],
        });
        index.calls.push(Edge {
            caller: id,
            callee: entry.function,
            kind: "entry",
            site: location(&project.sources, entry.span),
        });
        if let Some((_, target)) = entry.rest.as_ref().and_then(|r| r.search) {
            index.calls.push(Edge {
                caller: id,
                callee: target,
                kind: "entry",
                site: location(&project.sources, entry.span),
            });
        }
    }
}
pub(super) fn flows(project: &Project, program: &Analysis, index: &mut Index) {
    for entry in &program.http {
        let name = entry_name(entry);
        let Some(symbol) = index
            .symbols
            .iter()
            .find(|s| s.kind == "http" && s.name == name)
        else {
            continue;
        };
        let function = program.functions[entry.function].as_ref().unwrap();
        let mut labels = request_checks(entry, program, function, name);
        let transactional = function.effects.database_write && !entry.long;
        if transactional {
            labels.push(("transaction", "整体写事务".into(), None));
        }
        let search = entry.rest.as_ref().and_then(|r| r.search);
        let choice = search.map(|_| {
            let id = labels.len();
            labels.push(("branch", "是否提供搜索参数".into(), None));
            id
        });
        labels.push((
            "call",
            function.signature.label.clone(),
            Some(function.signature.name.clone()),
        ));
        let commit = if transactional {
            Some(labels.len())
        } else {
            None
        };
        if transactional {
            labels.push(("transaction", "提交整体事务".into(), None));
        }
        if entry.rest.is_some() {
            labels.push((
                "step",
                "按 Model 公开字段生成响应；不输出 private 字段".into(),
                None,
            ));
        }
        if function.effects.cookie {
            labels.push((
                "step",
                "业务成功后发送暂存的 Cookie；失败不发送".into(),
                None,
            ));
        }
        if function.effects.response_headers {
            labels.push(("step", "发送暂存响应头；失败不发送".into(), None));
        }
        labels.push(("exit", "返回 code / message / data".into(), None));
        let success = labels.len() - 1;
        let rollback = if transactional {
            let id = labels.len();
            labels.push((
                "transaction",
                "回滚并保留业务原错；记录清理失败".into(),
                None,
            ));
            Some(id)
        } else {
            None
        };
        let failure = labels.len();
        labels.push(("failure", "错误响应；内部原因仅记服务日志".into(), None));
        let filtered = search.map(|(_, target)| {
            let id = labels.len();
            labels.push((
                "call",
                "规范化搜索值；owner 与搜索条件同时进入 SQL".into(),
                Some(
                    program.functions[target]
                        .as_ref()
                        .unwrap()
                        .signature
                        .name
                        .clone(),
                ),
            ));
            id
        });
        let nodes = labels
            .into_iter()
            .map(|(kind, label, target)| flow::Node {
                kind,
                label,
                target,
                site: Some(location(&project.sources, entry.span)),
            })
            .collect::<Vec<_>>();
        let mut edges = (1..=success)
            .map(|to| flow::Edge {
                from: to - 1,
                to,
                label: if Some(to - 1) == choice {
                    "未提供"
                } else if nodes[to - 1].kind == "check" {
                    "通过"
                } else {
                    "成功"
                },
            })
            .collect::<Vec<_>>();
        if let (Some(from), Some(to)) = (choice, filtered) {
            edges.extend([
                flow::Edge {
                    from,
                    to,
                    label: "已提供",
                },
                flow::Edge {
                    from: to,
                    to: from + 2,
                    label: "成功",
                },
                flow::Edge {
                    from: to,
                    to: failure,
                    label: "失败",
                },
            ]);
        }
        for (from, node) in nodes[..=success].iter().enumerate() {
            if node.kind == "check" || node.kind == "call" || Some(from) == commit {
                edges.push(flow::Edge {
                    from,
                    to: if node.kind == "call" {
                        rollback.unwrap_or(failure)
                    } else {
                        failure
                    },
                    label: "失败",
                });
            }
        }
        if let Some(from) = rollback {
            edges.push(flow::Edge {
                from,
                to: failure,
                label: "",
            });
        }
        index.flows.push(flow::Flow {
            symbol: symbol.id,
            nodes,
            edges,
        });
    }
}

fn request_checks(
    entry: &HttpEntry,
    program: &Analysis,
    function: &Function,
    name: String,
) -> Vec<(&'static str, String, Option<String>)> {
    let mut labels = vec![
        ("entry", name, None),
        ("check", "站点 Host 校验".into(), None),
    ];
    if entry.access != HttpAccess::Public {
        labels.push(("check", "签名、站点与有效期 → 项目 verify".into(), None));
        if entry.access == HttpAccess::Protected
            || program.definitions.iter().any(|d| d.model.is_some())
            || !program.jobs.is_empty()
        {
            labels.push((
                "check",
                "按可信身份选择物理租户库；global 保留控制库".into(),
                None,
            ));
        }
        if entry.access == HttpAccess::Protected {
            labels.push(("check", "查询当前角色与精确入口权限".into(), None));
        }
    }
    if entry
        .functions()
        .any(|f| program.functions[f].as_ref().unwrap().effects.request)
    {
        labels.push(("step", "绑定真实请求元数据；不信任转发头".into(), None));
    }
    if function.effects.session {
        labels.push((
            "check",
            if entry.access == HttpAccess::Public && function.effects.cookie {
                "绑定本站点签发配置并校验 Cookie Origin"
            } else {
                "绑定本站点签发配置"
            }
            .into(),
            None,
        ));
    }
    labels.push((
        "check",
        "按参数类型解码；拒绝未知、重复及缺失字段".into(),
        None,
    ));
    if let Some(rest) = &entry.rest {
        if rest.detail {
            labels.push((
                "check",
                "路径 ID 必须为正整数；非法 ID 返回 404".into(),
                None,
            ));
        }
        if rest.owner.is_some() {
            labels.push((
                "check",
                if entry.method == "POST" {
                    "从可信身份注入 owner；客户端不能覆盖"
                } else {
                    "owner 条件进入实际 SQL；管理员角色也不能绕过"
                }
                .into(),
                None,
            ));
        }
    }
    labels
}

fn entry_name(entry: &HttpEntry) -> String {
    format!(
        "{} {}{}",
        entry.method,
        entry.path,
        if entry.rest.as_ref().is_some_and(|r| r.detail) {
            "/{id}"
        } else {
            ""
        }
    )
}
