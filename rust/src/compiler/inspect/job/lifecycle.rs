//! Job 图区分用户重验、系统任务、事务确认、重试及失租；不是运行轨迹。
use super::*;
pub(in crate::compiler::inspect) fn append(
    project: &Project,
    program: &Analysis,
    index: &mut Index,
) {
    for job in &program.jobs {
        let Some(symbol) = index
            .symbols
            .iter()
            .find(|s| s.kind == "job" && s.name == job.name)
        else {
            continue;
        };
        let transaction = if job.long {
            "释放确认连接；业务按显式 transaction flow 提交"
        } else {
            "开始业务与确认共用的事务"
        };
        let labels = [
            ("entry", job.name.as_str()),
            ("check", "选择 ready 物理队列并领取租约"),
            ("check", "核对 Job schema、策略与队列租户"),
            ("transaction", transaction),
            ("check", "重新核对可信物理租户与结构版本"),
            ("branch", "持久执行身份：System 或 User"),
            ("check", "User：重跑项目 verify 并核对原租户"),
            ("check", "User：检查当前站点、组件与入口权限"),
            ("check", "按声明解码 Job 载荷"),
            ("call", job.target.as_str()),
            ("check", "核对当前租约并确认完成"),
            (
                "transaction",
                if job.long {
                    "完成确认提交；已提交业务阶段保留"
                } else {
                    "业务与完成确认一起提交"
                },
            ),
            ("exit", "任务完成"),
            ("failure", "身份、权限或合同失效：blocked，不重试"),
            (
                "failure",
                if job.long {
                    "记录失败；保留已提交阶段并释放资源"
                } else {
                    "回滚业务事务并记录失败"
                },
            ),
            ("branch", "按已声明次数和间隔决定重试"),
            ("exit", "重试耗尽：dead"),
            ("failure", "失去租约：回滚未提交业务，不再确认或改写队列"),
            ("exit", "等待新 owner 继续处理"),
        ];
        let user = program
            .http
            .iter()
            .any(|entry| entry.access == HttpAccess::Protected);
        let mut positions = [None; 19];
        let nodes = labels
            .into_iter()
            .enumerate()
            .filter(|(id, _)| user || !matches!(id, 6 | 7))
            .enumerate()
            .map(|(position, (id, (kind, label)))| {
                positions[id] = Some(position);
                flow::Node {
                    kind,
                    label: label.into(),
                    target: (kind == "call").then(|| job.target.clone()),
                    site: Some(location(&project.sources, job.span)),
                }
            })
            .collect();
        let edges = [
            (0, 1, ""),
            (1, 2, "领取成功"),
            (2, 3, "匹配"),
            (2, 13, "不匹配"),
            (3, 4, ""),
            (4, 5, "就绪"),
            (4, 13, "停用/不匹配"),
            (4, 14, "基础设施失败"),
            (5, 8, "System"),
            (5, 6, "User"),
            (6, 7, "有效"),
            (6, 13, "身份失效"),
            (6, 14, "基础设施失败"),
            (7, 8, "有权限"),
            (7, 13, "撤权/组件停用"),
            (7, 14, "基础设施失败"),
            (8, 9, "有效"),
            (8, 13, "载荷不匹配"),
            (9, 10, "业务成功"),
            (9, 14, "失败/超时"),
            (10, 11, "租约有效"),
            (10, 17, "失租/确认失败"),
            (11, 12, "提交成功"),
            (11, 17, "提交失败"),
            (14, 15, ""),
            (15, 1, "允许重试"),
            (15, 16, "次数耗尽"),
            (17, 18, ""),
        ]
        .into_iter()
        .filter_map(|(from, mut to, mut label)| {
            if !user && from == 5 && to == 6 {
                to = 13;
                label = "User：未绑定 Provider";
            }
            Some(flow::Edge {
                from: positions[from]?,
                to: positions[to]?,
                label,
            })
        })
        .collect();
        index.flows.push(flow::Flow {
            symbol: symbol.id,
            nodes,
            edges,
        });
    }
}
