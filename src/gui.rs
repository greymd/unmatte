//! `unmatte --gui`: a local web UI. The browser holds the image and the undo
//! history; this server is stateless and runs the same core as the CLI.
use crate::{decode, encode, fail, unmatte, Opts};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::exit,
    thread,
};

const MAX_BODY: usize = 1 << 30;

type Reply = Result<(String, Vec<u8>), (u16, String)>;

/// Ok is (Content-Type plus any extra header lines, body); Err is (status, message).
fn route(method: &str, target: &str, mut body: Vec<u8>) -> Reply {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let arg = |k: &str| query.split('&').filter_map(|kv| kv.split_once('=')).find(|(n, _)| *n == k).map(|(_, v)| v);
    let num = |k: &str| arg(k).and_then(|v| v.parse::<usize>().ok()).ok_or((400, format!("missing or invalid '{k}'")));
    let bad = |e: String| (400, e);
    let dims = |len: usize| {
        let (w, h) = (num("w")?, num("h")?);
        if w == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(len) {
            return Err(bad("body is not w*h*4 bytes of RGBA".into()));
        }
        Ok((w, h))
    };
    match (method, path) {
        ("GET", "/") => Ok(("text/html; charset=utf-8".into(), include_str!("gui.html").into())),
        ("POST", "/decode") => {
            let (w, h, px) = decode(&body[..]).map_err(bad)?;
            Ok((format!("application/octet-stream\r\nX-Width: {w}\r\nX-Height: {h}"), px))
        }
        ("POST", "/apply") => {
            let (w, h) = dims(body.len())?;
            let o = Opts {
                threshold: num("threshold")?.min(255) as i32,
                grow: num("grow")?.min(1000) as i64,
                tt: 0,
                ot: 255,
                color: None,
                diagonal: arg("diagonal") == Some("1"),
                classic: arg("classic") == Some("1"),
            };
            unmatte(&mut body, w, h, &[(num("x")?, num("y")?)], &o).map_err(bad)?;
            Ok(("application/octet-stream".into(), body))
        }
        ("POST", "/encode") => {
            let (w, h) = dims(body.len())?;
            let mut out = Vec::new();
            encode(&mut out, w, h, &body, png::ColorType::Rgba).map_err(bad)?;
            Ok(("image/png".into(), out))
        }
        _ => Err((404, "not found".into())),
    }
}

fn handle(stream: TcpStream) -> std::io::Result<()> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(usize::MAX);
            }
        }
    }
    let reply = if len > MAX_BODY {
        Err((413, "image too large".to_string()))
    } else {
        let mut body = vec![0; len];
        r.read_exact(&mut body)?;
        route(method, target, body)
    };
    let (status, ctype, body) = match reply {
        Ok((c, b)) => (200, c, b),
        Err((s, m)) => (s, "text/plain; charset=utf-8".into(), m.into_bytes()),
    };
    let mut s = r.into_inner();
    write!(s, "HTTP/1.1 {status} -\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    s.write_all(&body)
}

pub fn serve(port: u16) -> ! {
    // Loopback only: the server has no authentication.
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| fail(1, &format!("cannot listen on 127.0.0.1:{port}: {e} (try --port N)")));
    let port = l.local_addr().map(|a| a.port()).unwrap_or(port);
    println!("unmatte GUI: open http://127.0.0.1:{port}/ in a browser (Ctrl+C to stop)");
    for s in l.incoming().flatten() {
        // One thread per connection so an idle browser preconnect cannot block the others.
        thread::spawn(move || handle(s));
    }
    exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_clears_the_clicked_region_and_rejects_bad_input() {
        // 5x5 white with a black centre pixel.
        let px: Vec<u8> = (0..25).flat_map(|i| if i == 12 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let (_, out) = route("POST", "/apply?w=5&h=5&x=0&y=0&threshold=15&grow=0", px.clone()).unwrap();
        assert_eq!(out[3], 0, "background is transparent");
        assert_eq!(out[12 * 4..12 * 4 + 4], [0, 0, 0, 255], "subject is untouched");

        let (ctype, png) = route("POST", "/encode?w=5&h=5", out.clone()).unwrap();
        assert_eq!(ctype, "image/png");
        let (headers, back) = route("POST", "/decode", png).unwrap();
        assert!(headers.contains("X-Width: 5") && back == out, "encode/decode round-trips");

        assert_eq!(route("POST", "/apply?w=5&h=6&x=0&y=0&threshold=15&grow=0", px.clone()).unwrap_err().0, 400);
        assert_eq!(route("POST", "/apply?w=5&h=5&x=5&y=0&threshold=15&grow=0", px).unwrap_err().0, 400);
        assert_eq!(route("GET", "/nope", vec![]).unwrap_err().0, 404);
    }
}
