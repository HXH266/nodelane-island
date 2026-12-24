//! 受控回环源：测试决定回包顺序，用同时在途的请求验证并发，不靠延时猜测。
use anyhow::Result;
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

type HeldRequest = (String, TcpStream);

pub fn gated_source(count: usize) -> Result<(String, impl Fn() -> Result<HeldRequest>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming().take(count) {
            let stream = stream.unwrap();
            let mut reader = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            let path = headers.split_whitespace().nth(1).unwrap().to_owned();
            if tx.send((path, stream)).is_err() {
                break;
            }
        }
    });
    Ok((base, move || Ok(rx.recv_timeout(Duration::from_secs(5))?)))
}
