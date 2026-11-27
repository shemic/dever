"""任务组合的真实 Dever 与独立 Tokio 参考；由 task.py 固定轮次并保存原始结果。"""


def parallel_source(language):
    if language == 'dever':
        return '''loop calculate(value: Int) (out: Int)
| each item in range(0, 4096) | result |
| out | sum (value + item) % 97 |
flow receive(value: Int) (out: Int)
| step | kind | parallel | do |
| left | calc | compute | parallel(calculate(value)) |
| right | calc | compute | parallel(calculate(value + 1)) |
| out | calc | - | left + right |
loop total(n: Int) (out: Int)
| each value in range(0, n) | result |
| out | sum receive(value) |
cmd total = total
'''
    kernel = '''fn calculate(value: i64) -> i64 {
    let mut sum = 0i64;
    for item in 0..4096i64 {
        sum = sum.checked_add(value.checked_add(item).unwrap() % 97).unwrap();
    }
    sum
}
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
'''
    if language == 'runtime':
        return kernel + '''    let result = dever_runtime::task::run(true, 4096, async |scope| {
        let mut sum = 0i64;
        for value in 0..n {
            let next = value.checked_add(1).unwrap();
            let (left, right) = dever_runtime::task::join!(
                scope.parallel(move || calculate(value)),
                scope.parallel(move || calculate(next))
            );
            sum = sum.checked_add(left.unwrap().checked_add(right.unwrap()).unwrap()).unwrap();
        }
        Ok::<_, ()>(sum)
    }).unwrap().unwrap();
    println!("{result}");
}
'''
    return '''use std::sync::Arc;
use tokio::{sync::Semaphore, runtime::Builder};
use tokio_util::task::{TaskTracker, AbortOnDropHandle};
''' + kernel + '''    let result = Builder::new_current_thread().max_blocking_threads(8).enable_time().build().unwrap().block_on(async {
        let workers = Arc::new(Semaphore::new(8));
        let tracker = TaskTracker::new();
        let calculate_async = async |value: i64| {
            let worker = workers.clone().acquire_owned().await.unwrap();
            let tracking = tracker.token();
            let task = AbortOnDropHandle::new(tokio::task::spawn_blocking(move || {
                let result = calculate(value);
                drop(worker);
                (result, tracking)
            }));
            task.await.unwrap().0
        };
        let mut sum = 0i64;
        for value in 0..n {
            let next = value.checked_add(1).unwrap();
            let (left, right) = tokio::join!(calculate_async(value), calculate_async(next));
            sum = sum.checked_add(left.checked_add(right).unwrap()).unwrap();
        }
        tracker.close();
        tracker.wait().await;
        sum
    });
    println!("{result}");
}
'''


def blocking_source(language, spawned):
    if language == 'dever':
        steps = '''| task | calc | run(dever.crypto.passwordVerify(password, hash)) |
| valid | calc | wait(task) |''' if spawned else '| valid | calc | blocking(dever.crypto.passwordVerify(password, hash)) |'
        return '''flow receive(value: Int, password: Secret, hash: Text) (out: Int)
| step | kind | do |
''' + steps + '''
| - | check | valid else Invalid |
| out | calc | value |
loop total(n: Int, password: Secret, hash: Text) (out: Int)
| each value in range(0, n) | result |
| out | sum receive(value, password, hash) |
cmd total = total
'''
    prefix = '''use argon2::{Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use zeroize::Zeroizing;
fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next().unwrap();
    if first == "--fixture" {
        let salt = SaltString::encode_b64(&[7u8; 16]).unwrap();
        println!("{}", Argon2::default().hash_password(b"public-benchmark-password", &salt).unwrap());
        return;
    }
    let n: i64 = first.parse().unwrap();
    let password = Zeroizing::new(args.next().unwrap().into_bytes());
    let encoded = args.next().unwrap();
'''
    if language == 'runtime':
        operation = 'spawn_blocking' if spawned else 'parallel'
        invocation = f'''let valid = scope.{operation}(move || dever_runtime::crypto::password_verify(&secret, &hash))'''
        invocation += '.unwrap().await.unwrap().unwrap();' if spawned else '.await.unwrap().unwrap();'
        return prefix + '''    let result = dever_runtime::task::run(true, 4096, async |scope| {
        let mut sum = 0i64;
        for value in 0..n {
            let secret = dever_runtime::value::secret::Secret::from_input(password.to_vec());
            let hash = encoded.clone();
            ''' + invocation + '''
            assert!(valid);
            sum = sum.checked_add(value).unwrap();
        }
        Ok::<_, ()>(sum)
    }).unwrap().unwrap();
    println!("{result}");
}
'''
    verify = '''use std::sync::Arc;
use tokio::{runtime::Builder, sync::Semaphore};
use tokio_util::{task::{TaskTracker, AbortOnDropHandle}, sync::CancellationToken};
fn verify(password: &[u8], encoded: &str) -> bool {
    assert!(encoded.len() <= 256);
    let hash = PasswordHash::new(encoded).unwrap();
    assert_eq!(hash.algorithm.as_str(), "argon2id");
    assert_eq!(hash.version, Some(19));
    assert!(hash.salt.is_some() && hash.hash.is_some());
    let limits = Params::default();
    assert!((Params::MIN_M_COST..=limits.m_cost()).contains(&hash.params.get_decimal("m").unwrap()));
    assert!((Params::MIN_T_COST..=limits.t_cost()).contains(&hash.params.get_decimal("t").unwrap()));
    assert!((Params::MIN_P_COST..=limits.p_cost()).contains(&hash.params.get_decimal("p").unwrap()));
    let params = Params::try_from(&hash).unwrap();
    assert!(params.output_len().unwrap_or(Params::DEFAULT_OUTPUT_LEN) <= Params::DEFAULT_OUTPUT_LEN);
    assert!(params.keyid().is_empty() && params.data().is_empty());
    Argon2::default().verify_password(password, &hash).is_ok()
}
'''
    call = '''let worker = workers.clone().acquire_owned().await.unwrap();
            let task = AbortOnDropHandle::new(tokio::task::spawn_blocking(move || {
                let result = verify(&secret, &hash);
                drop(worker);
                (result, tracking)
            }));
            let valid = task.await.unwrap().0;'''
    if spawned:
        call = '''let permit = capacity.clone().try_acquire_owned().unwrap();
            let workers = workers.clone();
            let cancel = cancelled.child_token();
            let task = tokio::spawn(async move {
                let worker = tokio::select! { biased;
                    () = cancel.cancelled() => return (false, tracking),
                    worker = workers.acquire_owned() => worker.unwrap(),
                };
                let result = tokio::task::spawn_blocking(move || {
                    if cancel.is_cancelled() { return (false, tracking); }
                    let result = verify(&secret, &hash);
                    drop(worker);
                    (result, tracking)
                }).await.unwrap();
                drop(permit);
                result
            });
            let valid = task.await.unwrap().0;'''
    return verify + prefix + '''    let result = Builder::new_current_thread().max_blocking_threads(8).enable_time().build().unwrap().block_on(async {
        let workers = Arc::new(Semaphore::new(8));
        let capacity = Arc::new(Semaphore::new(4096));
        let cancelled = CancellationToken::new();
        let tracker = TaskTracker::new();
        let mut sum = 0i64;
        for value in 0..n {
            let secret = password.clone();
            let hash = encoded.clone();
            let tracking = tracker.token();
            ''' + call + '''
            assert!(valid);
            sum = sum.checked_add(value).unwrap();
        }
        tracker.close();
        tracker.wait().await;
        sum
    });
    println!("{result}");
}
'''


def source(language, shape):
    if shape in {'blocking', 'blocking_run'}:
        return blocking_source(language, shape == 'blocking_run')
    if shape == 'parallel':
        return parallel_source(language)
    if language == 'dever':
        expression = {
            'timeout': 'timeout(run(identity(value)), 60000, fallback)',
            'race': 'race(run(identity(value)), run(identity(value)))',
        }
        body = f'| out | calc | {expression[shape]} |' if shape != 'group' else '''| tasks | calc | group(1) |
| - | calc | run(tasks, member(value)) |
| - | calc | run(tasks, member(value)) |
| - | calc | wait(tasks) |
| out | calc | value |'''
        return '''identity(value: Int) (out: Int) { out = value }
fallback() (out: Int) { out = -1 }
member(value: Int) () { check value >= 0 else Invalid }
flow receive(value: Int) (out: Int)
| step | kind | do |
''' + body + '''
loop total(n: Int) (out: Int)
| each value in range(0, n) | result |
| out | sum receive(value) |
cmd total = total
'''
    if language == 'runtime':
        body = {
            'timeout': '''let task = scope.spawn_leaf(async move { value }).unwrap();
            let received = match task.timeout(60000).await.unwrap() {
                dever_runtime::task::Timed::Ready(value) => value,
                dever_runtime::task::Timed::Expired(_) => -1,
            };''',
            'race': '''let mut first = scope.spawn_leaf(async move { value }).unwrap();
            let mut second = scope.spawn_leaf(async move { value }).unwrap();
            let (winner, result) = dever_runtime::task::select! { biased;
                result = &mut first => (0, result),
                result = &mut second => (1, result),
            };
            let mut cleanup = dever_runtime::task::Selection::new(scope);
            if winner == 0 { second.cancel(); cleanup.join(second).await; } else { first.cancel(); cleanup.join(first).await; }
            cleanup.finish(result.is_ok());
            let received = result.unwrap();''',
            'group': '''let mut group = dever_runtime::task::Group::new(scope, 1).unwrap();
            for _ in 0..2 {
                group.run(|| scope.spawn_leaf(async move {
                    if value < 0 { Err(()) } else { Ok(()) }
                })).await.unwrap().unwrap();
            }
            group.wait().await.unwrap().unwrap();
            let received = value;''',
        }[shape]
        return '''fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let result = dever_runtime::task::run(true, 4096, async |scope| {
        let mut sum = 0i64;
        for value in 0..n {
            ''' + body + '''
            sum = sum.checked_add(received).expect("sum overflow");
        }
        Ok::<_, ()>(sum)
    }).unwrap().unwrap();
    println!("{result}");
}
'''
    body = {
        'timeout': '''let mut task = launch(value);
            let deadline = tokio::time::Instant::now().checked_add(std::time::Duration::from_millis(60000)).unwrap();
            let received = tokio::select! { biased;
                result = &mut task => result.unwrap().0,
                () = tokio::time::sleep_until(deadline) => {
                    task.abort();
                    match task.await { Ok(_) => (), Err(error) if error.is_cancelled() => (), Err(error) => std::panic::resume_unwind(error.into_panic()) }
                    -1
                },
            };''',
        'race': '''let mut first = launch(value);
            let mut second = launch(value);
            let (winner, result) = tokio::select! { biased;
                result = &mut first => (0, result),
                result = &mut second => (1, result),
            };
            let loser = if winner == 0 { second } else { first };
            loser.abort();
            match loser.await { Ok(_) => (), Err(error) if error.is_cancelled() => (), Err(error) => std::panic::resume_unwind(error.into_panic()) }
            let received = result.unwrap().0;''',
        'group': '''let mut tasks = futures_util::stream::FuturesUnordered::new();
            for _ in 0..2 {
                while let Some(Some(result)) = tasks.next().now_or_never() { check_member(result); }
                if tasks.len() == 1 { check_member(tasks.next().await.unwrap()); }
                let permit = capacity.clone().try_acquire_owned().unwrap();
                let tracking = tracker.token();
                tasks.push(AbortOnDropHandle::new(tokio::spawn(async move {
                    let result = if value < 0 { Err(()) } else { Ok(()) };
                    drop(permit);
                    (result, tracking)
                })));
            }
            while let Some(result) = tasks.next().await { check_member(result); }
            let received = value;''',
    }[shape]
    return '''use std::sync::Arc;
use tokio::{sync::Semaphore, runtime::Builder};
use tokio_util::task::{TaskTracker, AbortOnDropHandle, task_tracker::TaskTrackerToken};
use futures_util::{FutureExt, StreamExt};
fn check_member(result: Result<(Result<(), ()>, TaskTrackerToken), tokio::task::JoinError>) {
    result.unwrap().0.unwrap();
}
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let result = Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
        let capacity = Arc::new(Semaphore::new(4096));
        let tracker = TaskTracker::new();
        let launch = |value: i64| {
            let permit = capacity.clone().try_acquire_owned().unwrap();
            let tracking = tracker.token();
            AbortOnDropHandle::new(tokio::spawn(async move { drop(permit); (value, tracking) }))
        };
        let mut sum = 0i64;
        for value in 0..n {
            ''' + body + '''
            sum = sum.checked_add(received).expect("sum overflow");
        }
        tracker.close();
        tracker.wait().await;
        sum
    });
    println!("{result}");
}
'''
