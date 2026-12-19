//! Asks web servers with Windows' own client, which knows the user's proxy and certificates.

use crate::log;
use std::ffi::c_void;
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Networking::WinHttp::*;
use windows::core::*;

const READ_AT_ONCE: usize = 64 * 1024;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            return Err(Error::from_win32());
        }
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Err(e) = unsafe { WinHttpCloseHandle(self.0) } {
            log::debug(format!("closing a web handle failed: {e}"));
        }
    }
}

pub struct Answer {
    pub status: u32,
    /// What the server says it sends, if it does.
    pub length: Option<u64>,
    // They close in this order: the request before its connection.
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

/// Sends a GET and waits for the head of the answer. `headers` are lines that end with CR LF.
pub fn get(url: &str, headers: &str, timeout_ms: i32) -> Result<Answer> {
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        dwExtraInfoLength: u32::MAX,
        ..Default::default()
    };
    unsafe {
        WinHttpCrackUrl(&wide, 0, &mut parts)?;
        if parts.dwHostNameLength == 0 {
            return Err(Error::new(E_INVALIDARG, "no server in the address"));
        }
        let text = |at: PWSTR, length: u32| {
            HSTRING::from_wide(std::slice::from_raw_parts(at.0, length as usize))
        };
        let host = text(parts.lpszHostName, parts.dwHostNameLength)?;
        // The query follows the path in the same text.
        let length = parts.dwUrlPathLength + parts.dwExtraInfoLength;
        let path = text(parts.lpszUrlPath, length)?;
        let agent = HSTRING::from(concat!("GlassDock/", env!("CARGO_PKG_VERSION")));
        let none = PCWSTR::null();
        let proxy = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let session = Handle::new(WinHttpOpen(&agent, proxy, none, none, 0))?;
        WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)?;
        let connection = Handle::new(WinHttpConnect(session.0, &host, parts.nPort, 0))?;
        let secure = if parts.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            none,
            none,
            std::ptr::null(),
            secure,
        ))?;
        let headers: Vec<u16> = headers.encode_utf16().collect();
        let headers = (!headers.is_empty()).then_some(&headers[..]);
        WinHttpSendRequest(request.0, headers, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let status = number(&request, WINHTTP_QUERY_STATUS_CODE)?;
        let length = number(&request, WINHTTP_QUERY_CONTENT_LENGTH).ok();
        Ok(Answer {
            status,
            length: length.map(u64::from),
            request,
            _connection: connection,
            _session: session,
        })
    }
}

fn number(request: &Handle, what: u32) -> Result<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            what | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut value).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;
    }
    Ok(value)
}

impl Answer {
    /// Hands over the answer piece by piece; an error from `take` ends it.
    pub fn read(&self, mut take: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let mut piece = vec![0u8; READ_AT_ONCE];
        loop {
            let (at, room, mut read) = (piece.as_mut_ptr().cast(), piece.len() as u32, 0);
            unsafe { WinHttpReadData(self.request.0, at, room, &mut read)? };
            if read == 0 {
                return Ok(());
            }
            take(&piece[..read as usize])?;
        }
    }

    /// All of it, if it is no longer than `most` bytes.
    pub fn text(&self, most: usize) -> Result<String> {
        let mut all = Vec::new();
        self.read(|piece| {
            if all.len() + piece.len() > most {
                return Err(Error::new(E_OUTOFMEMORY, "the answer is too long"));
            }
            all.extend_from_slice(piece);
            Ok(())
        })?;
        Ok(String::from_utf8_lossy(&all).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn an_answer_comes_with_its_status_and_length() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a/b?c=d", server.local_addr().unwrap());
        let serve = std::thread::spawn(move || {
            let (mut peer, _) = server.accept().unwrap();
            let mut heard = Vec::new();
            let mut piece = [0u8; 1024];
            while !heard.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = peer.read(&mut piece).unwrap();
                heard.extend_from_slice(&piece[..n]);
            }
            peer.write_all(b"HTTP/1.1 429 Slow\r\nContent-Length: 5\r\n\r\nhello")
                .unwrap();
            String::from_utf8(heard).unwrap()
        });
        let answer = get(&url, "X-Test: yes\r\n", 5000).unwrap();
        assert_eq!((answer.status, answer.length), (429, Some(5)));
        assert!(answer.text(4).is_err());
        let heard = serve.join().unwrap();
        assert!(heard.starts_with("GET /a/b?c=d HTTP/1.1\r\n"), "{heard}");
        assert!(heard.contains("X-Test: yes\r\n"));
    }

    #[test]
    fn a_bad_address_is_an_error() {
        assert!(get("nonsense", "", 1000).is_err());
    }
}
