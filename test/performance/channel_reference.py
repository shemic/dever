"""有界通道真实生产/消费；独立 Rust 直接用 async-channel，不引用 Dever 运行库。"""


def source(language):
    if language == 'dever':
        return '''flow sendOne(channel: Channel<Int>, value: Int) ()
| step | kind | do |
| - | calc | send(channel, value) |
loop produce(channel: Channel<Int>, n: Int) ()
| each value in range(0, n) | result |
| - | do sendOne(channel, value) |
flow producer(channel: Channel<Int>, n: Int) ()
| step | kind | do |
| - | loop | produce(channel, n) |
| - | calc | close(channel) |
flow readOne(channel: Channel<Int>) (out: Int)
| step | kind | do |
| value | calc | receive(channel) |
| - | check | value != null else Invalid |
| out | calc | value |
loop consume(channel: Channel<Int>, n: Int) (out: Int)
| each value in range(0, n) | result |
| out | sum readOne(channel) |
flow total(n: Int) (out: Int)
| step | kind | do |
| channel | calc | channel<Int>(64) |
| task | calc | run(producer(channel, n)) |
| out | loop | consume(channel, n) |
| - | calc | wait(task) |
cmd total = total
'''
    if language == 'runtime':
        return '''fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let sum = dever_runtime::task::run(true, 4096, async |scope| {
        let channel = dever_runtime::channel::Channel::new(64).unwrap();
        let output = channel.clone();
        let producer = scope.spawn_leaf(async move {
            for value in 0..n { output.send(value).await.unwrap(); }
            output.close();
        }).unwrap();
        let mut sum = 0i64;
        for _ in 0..n {
            let value = channel.receive().await.map_err(|_| "unexpected close")?;
            sum = sum.checked_add(value).unwrap();
        }
        producer.wait().await.unwrap();
        Ok::<_, &str>(sum)
    }).unwrap().unwrap();
    println!("{sum}");
}
'''
    return '''use std::sync::Arc;
use tokio_util::task::{TaskTracker, AbortOnDropHandle};
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let sum = runtime.block_on(async {
        let (sender, receiver) = async_channel::bounded(64);
        let capacity = Arc::new(tokio::sync::Semaphore::new(4096));
        let permit = capacity.clone().try_acquire_owned().unwrap();
        let tracker = TaskTracker::new();
        let tracking = tracker.token();
        let producer = AbortOnDropHandle::new(tokio::spawn(async move {
            for value in 0..n { sender.send(value).await.unwrap(); }
            sender.close();
            drop(permit);
            tracking
        }));
        let mut sum = 0i64;
        for _ in 0..n {
            let value = receiver.recv().await.map_err(|_| "unexpected close")?;
            sum = sum.checked_add(value).unwrap();
        }
        drop(producer.await.unwrap());
        tracker.close();
        tracker.wait().await;
        Ok::<_, &str>(sum)
    }).unwrap();
    println!("{sum}");
}
'''
