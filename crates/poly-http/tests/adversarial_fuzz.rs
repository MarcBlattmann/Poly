//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-http`.
//!
//! Exercises URL cracking/parsing, HTTP date parsing, header line parsing,
//! incremental HTTP/1.1 response parsing (including `MAX_HEAD` single-feed,
//! chunk-size line cap, unbounded trailer OOM regression, and linear-time large
//! chunked streams), and bounded gzip/zlib/deflate decompression.

use poly_http::{compress, date, request, response, url};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

#[test]
fn oversized_head_chunk_line_and_trailer_are_bounded() {
    // 1. Single-feed head larger than MAX_HEAD containing "\r\n\r\n" must fail.
    let mut big_head = b"HTTP/1.1 200 OK\r\nX-Big: ".to_vec();
    big_head.resize(response::MAX_HEAD + 128, b'A');
    big_head.extend_from_slice(b"\r\n\r\n");
    let mut p = response::Parser::new(false);
    assert!(p.feed(&big_head).is_err());

    // 2. Single-feed chunk-size line > 1024 bytes containing "\r\n" must fail.
    let mut p = response::Parser::new(false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    let mut big_chunk = b"1;ext=".to_vec();
    big_chunk.resize(2048, b'z');
    big_chunk.extend_from_slice(b"\r\nX\r\n0\r\n\r\n");
    assert!(p.feed(&big_chunk).is_err());

    // 3. Unbounded chunked trailers exceeding MAX_HEAD must fail instead of looping/OOM.
    let mut p = response::Parser::new(false);
    p.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n").unwrap();
    let line = b"X-Trailer: 0123456789abcdef0123456789abcdef\r\n";
    let mut rejected = false;
    for _ in 0..((response::MAX_HEAD / line.len()) + 8) {
        if p.feed(line).is_err() {
            rejected = true;
            break;
        }
    }
    assert!(rejected, "unbounded chunked trailers must be rejected");

    // 4. Thousands of 1-byte chunks fed in one buffer complete cleanly in linear time.
    let mut many = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..8000 {
        many.extend_from_slice(b"1\r\na\r\n");
    }
    many.extend_from_slice(b"0\r\n\r\n");
    let mut p = response::Parser::new(false);
    p.feed(&many).unwrap();
    let mut total = 0usize;
    let mut out = [0u8; 512];
    loop {
        let n = p.read(&mut out);
        if n == 0 {
            break;
        }
        total += n;
    }
    assert_eq!(total, 8000);
    assert!(p.is_done());
}

#[test]
fn deterministic_prng_http_fuzz() {
    let mut rng = Rng::new(0x4854_5450_5f46_555a);

    // Fuzz URL, date, request headers, and response parser.
    for _ in 0..400 {
        let len = rng.usize(512);
        let mut raw = vec![0u8; len];
        for b in &mut raw {
            *b = (rng.next() & 0xff) as u8;
        }

        // Feed response parser both as one slice and in irregular chunks.
        for head_req in [false, true] {
            let mut p = response::Parser::new(head_req);
            let _ = p.feed(&raw);
            let _ = p.eof();
            let mut dst = [0u8; 64];
            let _ = p.read(&mut dst);

            let mut p2 = response::Parser::new(head_req);
            let mut pos = 0;
            while pos < raw.len() {
                let step = 1 + rng.usize(19);
                let end = (pos + step).min(raw.len());
                if p2.feed(&raw[pos..end]).is_err() {
                    break;
                }
                pos = end;
            }
            let _ = p2.eof();
        }

        // Bounded decompression on random inputs.
        let _ = compress::gzip_decompress(&raw, 4096);
        let _ = compress::zlib_decompress(&raw, 4096);
        let _ = compress::inflate(&raw, 4096);

        // Printable ASCII mutations for string parsers.
        let ascii: String = raw.iter().map(|&b| (0x20 + (b % 95)) as char).collect();
        let _ = url::parse(&ascii);
        let _ = url::parse(&format!("http://{ascii}"));
        let _ = date::parse_http_date(&ascii);
        let _ = request::parse_lines(&ascii);
    }

    // Mutate valid chunked & Content-Length HTTP responses.
    let seeds: [&[u8]; 3] = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;ext=1\r\nhello\r\n0\r\nX-End: 1\r\n\r\n",
        b"HTTP/1.1 204 No Content\r\nX-Test: a\r\n\r\n",
    ];
    for seed in seeds {
        for len in 0..=seed.len() {
            let mut p = response::Parser::new(false);
            let _ = p.feed(&seed[..len]);
            let _ = p.eof();
        }
        for _ in 0..100 {
            let mut buf = seed.to_vec();
            for _ in 0..(1 + rng.usize(8)) {
                let idx = rng.usize(buf.len());
                buf[idx] = (rng.next() & 0xff) as u8;
            }
            let mut p = response::Parser::new(false);
            let _ = p.feed(&buf);
            let _ = p.eof();
        }
    }
}
