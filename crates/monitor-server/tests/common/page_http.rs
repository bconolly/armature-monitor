//! The few requests a test makes to a running monitor's page port, as the browser would.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub fn code_of(url: &str) -> &str {
    url.split("?launch=").nth(1).expect("a launch url")
}

pub fn host_of(url: &str) -> String {
    let rest = url.trim_start_matches("http://");
    rest.split('/').next().unwrap().to_owned()
}

/// One request on its own connection; the whole response as text.
pub fn request(host: &str, line: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut c = TcpStream::connect(host).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut head = format!("{line} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    write!(c, "{head}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    c.read_to_string(&mut response).unwrap();
    response
}

/// GET `/?launch=<code>`. Returns the status line and, for a 200, the browser token the
/// page carries.
pub fn redeem(url: &str, code: &str) -> (String, Option<String>) {
    let body = request(&host_of(url), &format!("GET /?launch={code}"), &[], "");
    let status = body.lines().next().unwrap_or_default().to_owned();
    let token = body
        .split("name=\"monitor-token\" content=\"")
        .nth(1)
        .and_then(|t| t.split('"').next())
        .map(str::to_owned)
        .filter(|t| !t.is_empty());
    (status, token)
}
