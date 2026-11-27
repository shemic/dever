"""共享单次异步流的真实消费，包含来源构造、关闭及别名结束检查。"""


def source(language):
    if language == 'dever':
        return '''loop numbers(n: Int) (out: List<Int>)
| each value in range(0, n) | result |
| out | list value |
loop sum(values: AsyncStream<Int>) (out: Int)
| each value in values | result |
| out | sum value |
loop count(values: AsyncStream<Int>) (out: Int)
| each value in values | result |
| out | count |
flow total(n: Int) (out: Int)
| step | kind | do |
| values | calc | stream(numbers(n)) |
| out | loop | sum(values) |
| remaining | loop | count(values) |
| - | check | remaining == 0 else Invalid |
cmd total = total
'''
    if language == 'runtime':
        return '''fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let out = dever_runtime::task::execute(true, async {
        let values = (0..n).collect::<Vec<_>>();
        let values = dever_runtime::stream::AsyncStream::values(values);
        let out = {
            let _consume = values.close_on_drop();
            let mut sum = 0i64;
            while let Some(value) = values.next().await.unwrap() { sum = sum.checked_add(value).unwrap(); }
            sum
        };
        assert_eq!(values.next().await.unwrap(), None);
        out
    }).unwrap();
    println!("{out}");
}
'''
    return '''use futures_util::{stream, Stream, StreamExt};
use std::{pin::Pin, sync::Arc};
use tokio::sync::{Mutex, Semaphore};
type Source = Pin<Box<dyn Stream<Item = Result<i64, ()>> + Send>>;
struct Shared { source: Mutex<Option<Source>>, closed: Semaphore }
struct Consume<'a>(&'a Shared);
impl Drop for Consume<'_> {
    fn drop(&mut self) {
        self.0.closed.close();
        if let Ok(mut source) = self.0.source.try_lock() { source.take(); }
    }
}
async fn next(shared: &Shared) -> Option<i64> {
    let mut source = shared.source.lock().await;
    let value = match source.as_mut() {
        None => return None,
        Some(source) => tokio::select! {
            biased;
            _ = shared.closed.acquire() => None,
            value = source.next() => value,
        },
    };
    if matches!(value, None | Some(Err(_))) { source.take(); }
    value.transpose().unwrap()
}
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let out = runtime.block_on(async {
        let values = (0..n).collect::<Vec<_>>();
        let shared = Arc::new(Shared { source: Mutex::new(Some(Box::pin(stream::iter(values.into_iter().map(Ok))))), closed: Semaphore::new(0) });
        let out = {
            let _consume = Consume(&shared);
            let mut sum = 0i64;
            while let Some(value) = next(&shared).await { sum = sum.checked_add(value).unwrap(); }
            sum
        };
        assert_eq!(next(&shared).await, None);
        out
    });
    println!("{out}");
}
'''
