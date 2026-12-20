use super::Output;
use anyhow::{Context, Result, bail, ensure};
use netstat_esr::{AddressFamilyFlags, ProtocolFlags, ProtocolSocketInfo, get_sockets_info};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    net::ToSocketAddrs,
    time::{Duration, Instant},
};

pub fn tcp() -> Result<Vec<Value>> {
    let sockets = get_sockets_info(
        AddressFamilyFlags::IPV4 | AddressFamilyFlags::IPV6,
        ProtocolFlags::TCP,
    )?;
    let mut rows = Vec::new();
    for s in sockets {
        if let ProtocolSocketInfo::Tcp(t) = s.protocol_socket_info {
            rows.push(json!({"LocalAddress":t.local_addr.to_string(),"LocalPort":t.local_port,"RemoteAddress":t.remote_addr.to_string(),"RemotePort":t.remote_port,"State":format!("{:?}",t.state),"OwningProcess":s.associated_pids.first()}));
        }
    }
    rows.sort_by_key(|v| v["LocalPort"].as_u64());
    Ok(rows)
}

pub struct Request {
    pub url: String,
    pub method: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    pub seconds: f64,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: "GET".into(),
            body: Vec::new(),
            headers: Vec::new(),
            seconds: 30.,
        }
    }
}

impl Request {
    pub fn send(self) -> Result<(u16, Vec<u8>)> {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::try_from_secs_f64(self.seconds)?))
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let mut builder = ureq::http::Request::builder()
            .method(self.method.to_ascii_uppercase().as_str())
            .uri(self.url);
        for (key, value) in self.headers {
            builder = builder.header(key, value);
        }
        let response = agent.run(builder.body(self.body)?)?;
        let code = response.status().as_u16();
        let mut data = Vec::new();
        response.into_body().into_reader().read_to_end(&mut data)?;
        Ok((code, data))
    }
}

fn curl(args: &[String]) -> Result<Output> {
    let mut it = args.iter();
    let mut request = Request::default();
    let (mut output, mut fail, mut format) = (None, false, None);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" | "--output" => output = Some(it.next().context("missing output")?),
            "-w" | "--write-out" => format = Some(it.next().context("missing output format")?),
            "-X" | "--request" => {
                request.method = it.next().context("missing HTTP method")?.clone()
            }
            "-H" | "--header" => {
                let (key, value) = it
                    .next()
                    .context("missing header")?
                    .split_once(':')
                    .context("expected header: value")?;
                request
                    .headers
                    .push((key.trim().into(), value.trim().into()));
            }
            "-m" | "--max-time" => {
                request.seconds = it.next().context("missing timeout")?.parse()?
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" => {
                let data = it.next().context("missing body")?;
                if request.method == "GET" {
                    request.method = "POST".into();
                }
                request.body = if let Some(file) = data.strip_prefix('@')
                    && arg != "--data-raw"
                {
                    if file == "-" {
                        super::stdin()?
                    } else {
                        fs::read(file)?
                    }
                } else {
                    data.as_bytes().to_vec()
                };
            }
            "--fail" => fail = true,
            "--silent" | "--show-error" | "--location" => {}
            _ if arg.starts_with('-') => {
                ensure!(
                    arg[1..].chars().all(|c| "fsSL".contains(c)),
                    "unsupported curl option {arg}"
                );
                fail |= arg.contains('f');
            }
            _ => {
                ensure!(request.url.is_empty(), "expected one URL");
                request.url = arg.clone();
            }
        }
    }
    ensure!(!request.url.is_empty(), "curl URL");
    let (code, mut body) = request.send()?;
    if fail && code >= 400 {
        return Ok(Output::fail(22, format!("HTTP {code}")));
    }
    if let Some(path) = output
        && path != "-"
    {
        if !matches!(path.as_str(), "NUL" | "/dev/null") {
            fs::write(path, &body)?;
        }
        body.clear();
    }
    if let Some(format) = format {
        body.extend(
            format
                .replace("%{http_code}", &code.to_string())
                .replace("\\n", "\n")
                .bytes(),
        );
    }
    Ok(Output::bytes(body))
}

#[cfg(windows)]
fn echo(ip: std::net::Ipv4Addr, wait: u32) -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        NetworkManagement::IpHelper::{
            ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
        },
    };
    let mut reply = [0u64; 64];
    let data = b"ye";
    let result = unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().into());
        }
        let count = IcmpSendEcho(
            handle,
            u32::from_ne_bytes(ip.octets()),
            data.as_ptr().cast(),
            data.len() as u16,
            std::ptr::null(),
            reply.as_mut_ptr().cast(),
            std::mem::size_of_val(&reply) as u32,
            wait,
        );
        IcmpCloseHandle(handle);
        count > 0 && (*reply.as_ptr().cast::<ICMP_ECHO_REPLY>()).Status == 0
    };
    Ok(result)
}

#[cfg(not(windows))]
fn echo(_: std::net::Ipv4Addr, _: u32) -> Result<bool> {
    bail!("ICMP currently needs Windows")
}

pub fn run(name: &str, args: &[String]) -> Result<Output> {
    if name == "curl" {
        return curl(args);
    }
    let mut it = args.iter();
    let (mut host, mut count, mut wait) = (None, 1usize, 1000u32);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-n" | "-c" => count = it.next().context("missing count")?.parse()?,
            "-w" => wait = it.next().context("missing timeout")?.parse()?,
            "-4" => {}
            _ if arg.starts_with('-') => bail!("unsupported ping option {arg}"),
            _ => {
                ensure!(host.is_none(), "expected one host");
                host = Some(arg.as_str());
            }
        }
    }
    let ip = (host.context("ping HOST")?, 0)
        .to_socket_addrs()?
        .find_map(|a| match a.ip() {
            std::net::IpAddr::V4(v) => Some(v),
            _ => None,
        })
        .context("no IPv4 address")?;
    let start = Instant::now();
    let mut hits = 0;
    for i in 0..count {
        if i != 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        if echo(ip, wait)? {
            hits += 1;
        }
    }
    Ok(Output {
        code: i32::from(hits == 0),
        ..Output::line(format!(
            "{ip} {hits}/{count} replies · {}ms",
            start.elapsed().as_millis()
        ))
    })
}
