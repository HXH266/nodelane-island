use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

pub fn index(base: &str) -> String {
    json!({
        "version": "3.0.0",
        "resources": [
            {"@type":"PackageBaseAddress/3.0.0", "@id":format!("{base}/v3/flatcontainer/")},
            {"@type":"RegistrationsBaseUrl/3.6.0", "@id":format!("{base}/v3/registration/")},
            {"@type":"SearchQueryService/3.5.0", "@id":format!("{base}/v3/search")},
            {"@type":"PackagePublish/2.0.0", "@id":format!("{base}/api/v2/package")},
            {"@type":"PackageDetailsUriTemplate/5.1.0", "@id":format!("{base}/packages/{{id}}/{{version}}")}
        ]
    }).to_string()
}

pub fn reply(status: u16, body: &(impl AsRef<[u8]> + ?Sized)) -> Vec<u8> {
    let body = body.as_ref();
    let mut response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

pub fn catalog(base: &str, seq: u8) -> Vec<u8> {
    let at = format!("2026-12-18T00:00:{seq:02}Z");
    let page = |n, time: &str| json!({"@id":format!("{base}/v3/catalog/pages/{n}.json"), "commitTimeStamp":time});
    let mut pages = vec![page(0, "2026-12-17T23:59:59Z")];
    if seq == 2 {
        pages.push(page(1, "2026-12-18T00:00:01Z"));
    }
    pages.push(page(pages.len(), &at));
    let body = json!({"commitTimeStamp":at, "count":pages.len(), "items":pages}).to_string();
    format!("HTTP/1.1 200 OK\r\nETag: \"{seq}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

// 逐次回放真实 HTTP 报文并记录收到的请求；只绑定随机回环端口。
pub fn server(replies: impl FnOnce(&str) -> Vec<Vec<u8>>) -> (String, Receiver<(String, Vec<u8>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let replies = replies(&base);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for response in replies {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
            }
            let len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            let mut data = vec![0; len];
            reader.read_exact(&mut data).unwrap();
            tx.send((headers, data)).unwrap();
            // 超限时客户端可在写完前断开。
            let _ = socket.write_all(&response);
        }
    });
    (base, rx)
}
