"""真实回环 TCP：持久连接逐次写入一个变化字节、读回并核验；独立参考不引用运行库。"""


def source(language):
    if language == 'runtime':
        return '''use dever_runtime::{Bytes, net, task};
async fn measure(n: i64, scope: &task::Scope) -> i64 {
    let listener = net::listen("127.0.0.1", 0, scope).await.unwrap();
    let client = net::connect_timeout("127.0.0.1", listener.port().unwrap(), 1000).await.unwrap();
    let server = listener.accept().await.unwrap();
    let pattern = Bytes::from((0..251u8).collect::<Vec<_>>());
    let mut count = 0i64;
    for value in 0..n {
        let index = (value % 251) as usize;
        let piece = pattern.slice(index..index + 1);
        client.write(&piece).await.unwrap();
        let received = server.read(1).await.unwrap().unwrap();
        assert_eq!(received.as_ref(), &[index as u8]);
        count = count.checked_add(1).unwrap();
    }
    client.close().unwrap(); server.close().unwrap(); listener.close().unwrap();
    count
}
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    println!("{}", task::run(true, 4096, async |scope| Ok::<_, ()>(measure(n, scope).await)).unwrap().unwrap());
}
'''
    if language == 'dever':
        return '''loop pattern() (out: List<Int>)
| each value in range(0, 251) | result |
| out | list value |
rule readByte(state: dever.io.ReadState) (out: Bytes)
| state | out |
| Read(bytes) | bytes |
| End | fail(Invalid) |
verified(value: Int?, expected: Int) (out: Int) {
  check value == expected else Invalid
  out = 1
}
flow transfer(client: dever.system.Socket, server: dever.system.Socket, bytes: Bytes, value: Int) (out: Int)
| step | kind | do |
| piece | calc | dever.bytes.slice(bytes, value % 251, value % 251 + 1) |
| - | flow | dever.net.write(client, piece) |
| state | flow | dever.net.read(server, 1) |
| received | rule | readByte(state) |
| out | calc | verified(dever.bytes.at(received, 0), value % 251) |
loop transfers(client: dever.system.Socket, server: dever.system.Socket, bytes: Bytes, n: Int) (out: Int)
| each value in range(0, n) | result |
| out | sum transfer(client, server, bytes, value) |
flow measure(n: Int) (out: Int)
| step | kind | do |
| listener | flow | dever.net.listen("127.0.0.1", 0) |
| port | flow | dever.net.port(listener) |
| client | flow | dever.net.connectTimeout("127.0.0.1", port, 1000) |
| server | flow | dever.net.accept(listener) |
| bytes | calc | dever.bytes.fromInts(pattern()) |
| out | loop | transfers(client, server, bytes, n) |
| - | flow | dever.net.close(client) |
| - | flow | dever.net.close(server) |
| - | flow | dever.net.closeListener(listener) |
cmd bench = measure
'''
    if language == 'rust':
        return '''use bytes::{Bytes, BufMut};
use std::io::ErrorKind;
use tokio::{net::{TcpListener, TcpStream}, io::AsyncWriteExt};
async fn measure(n: i64) -> i64 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let server = listener.accept().await.unwrap().0;
    client.set_nodelay(true).unwrap(); server.set_nodelay(true).unwrap();
    let pattern = Bytes::from((0..251u8).collect::<Vec<_>>());
    let mut count = 0i64;
    for value in 0..n {
        let index = (value % 251) as usize;
        let piece = pattern.slice(index..index + 1);
        client.write_all(&piece).await.unwrap();
        server.readable().await.unwrap();
        let mut buffer = Vec::new(); buffer.try_reserve_exact(1).unwrap();
        loop {
            match server.try_read_buf(&mut (&mut buffer).limit(1)) {
                Ok(1) => break,
                Ok(_) => panic!("unexpected EOF"),
                Err(error) if error.kind() == ErrorKind::WouldBlock => server.readable().await.unwrap(),
                Err(error) => panic!("{error}"),
            }
        }
        let received = Bytes::from(buffer);
        assert_eq!(received.as_ref(), &[index as u8]);
        count = count.checked_add(1).unwrap();
    }
    count
}
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    println!("{}", runtime.block_on(measure(n)));
}
'''
    return '''package main
import ("fmt"; "io"; "net"; "os"; "strconv")
func main() {
    n, err := strconv.ParseInt(os.Args[1], 10, 64); if err != nil { panic(err) }
    listener, err := net.ListenTCP("tcp", &net.TCPAddr{IP: net.IPv4(127,0,0,1)}); if err != nil { panic(err) }; defer listener.Close()
    client, err := net.DialTCP("tcp", nil, listener.Addr().(*net.TCPAddr)); if err != nil { panic(err) }; defer client.Close()
    server, err := listener.AcceptTCP(); if err != nil { panic(err) }; defer server.Close()
    if err := client.SetNoDelay(true); err != nil { panic(err) }
    if err := server.SetNoDelay(true); err != nil { panic(err) }
    pattern := make([]byte, 251); for i := range pattern { pattern[i] = byte(i) }
    count := int64(0)
    for value := int64(0); value < n; value++ {
        index := value % 251
        if size, err := client.Write(pattern[index:index+1]); err != nil || size != 1 { panic("write failed") }
        received := make([]byte, 1); if _, err := io.ReadFull(server, received); err != nil { panic(err) }
        if received[0] != byte(index) { panic("byte mismatch") }
        next := count + 1; if next < count { panic("count overflow") }; count = next
    }
    fmt.Println(count)
}
'''
