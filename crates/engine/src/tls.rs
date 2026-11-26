//! Windows Schannel TLS 1.2/1.3 client stream over `TcpStream` using Win32 SSPI,
//! enabling encrypted `rtmps://` streaming (Kick, Twitch, YouTube, custom) with
//! zero external TLS crates and native Windows root certificate validation.
use std::{
    ffi::c_void,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{SEC_E_INCOMPLETE_MESSAGE, SEC_E_OK, SEC_I_CONTEXT_EXPIRED, SEC_I_CONTINUE_NEEDED, SEC_I_RENEGOTIATE},
        Security::{
            Authentication::Identity::{
                AcquireCredentialsHandleW, DecryptMessage, DeleteSecurityContext, EncryptMessage, FreeContextBuffer, FreeCredentialsHandle, ISC_REQ_ALLOCATE_MEMORY, ISC_REQ_CONFIDENTIALITY,
                ISC_REQ_REPLAY_DETECT, ISC_REQ_SEQUENCE_DETECT, ISC_REQ_STREAM, InitializeSecurityContextW, QueryContextAttributesW, SCH_CRED_NO_DEFAULT_CREDS, SCH_USE_STRONG_CRYPTO,
                SCHANNEL_CRED, SCHANNEL_CRED_VERSION, SECBUFFER_DATA, SECBUFFER_EMPTY, SECBUFFER_EXTRA, SECBUFFER_STREAM_HEADER, SECBUFFER_STREAM_TRAILER, SECBUFFER_TOKEN, SECBUFFER_VERSION,
                SECPKG_ATTR_STREAM_SIZES, SECPKG_CRED_OUTBOUND, SECURITY_NATIVE_DREP, SecBuffer, SecBufferDesc, SecPkgContext_StreamSizes, UNISP_NAME_W,
            },
            Credentials::SecHandle,
        },
    },
    core::HSTRING,
};

/// Slices an outgoing plaintext buffer into Schannel record-sized chunks.
pub(crate) fn chunk_plain_len(remaining: usize, max_message: usize) -> usize {
    remaining.min(max_message.max(1))
}

/// An authenticated, encrypted Schannel TLS client stream wrapping a `TcpStream`.
pub(crate) struct TlsStream {
    socket: TcpStream,
    creds: SecHandle,
    ctx: SecHandle,
    sizes: SecPkgContext_StreamSizes,
    enc_buf: Vec<u8>,
    dec_buf: Vec<u8>,
    dec_pos: usize,
    tx_buf: Vec<u8>,
}

impl TlsStream {
    /// Performs a TLS client handshake on `socket` with SNI and certificate hostname validation for `host`.
    pub fn connect(mut socket: TcpStream, host: &str) -> io::Result<Self> {
        let mut creds = SecHandle::default();
        let cred = SCHANNEL_CRED {
            dwVersion: SCHANNEL_CRED_VERSION,
            dwFlags: SCH_CRED_NO_DEFAULT_CREDS | SCH_USE_STRONG_CRYPTO,
            ..Default::default()
        };
        unsafe {
            AcquireCredentialsHandleW(None, UNISP_NAME_W, SECPKG_CRED_OUTBOUND, None, Some((&cred as *const SCHANNEL_CRED).cast()), None, None, &mut creds, None)
                .map_err(|e| io::Error::other(format!("TLS credentials failed: {}", e.message())))?;
        }
        let target = HSTRING::from(host);
        let flags = ISC_REQ_SEQUENCE_DETECT | ISC_REQ_REPLAY_DETECT | ISC_REQ_CONFIDENTIALITY | ISC_REQ_ALLOCATE_MEMORY | ISC_REQ_STREAM;
        let mut ctx = SecHandle::default();
        let mut have_ctx = false;
        let mut in_bytes: Vec<u8> = Vec::with_capacity(16_384);

        let handshake = (|| -> io::Result<()> {
            loop {
                let mut out_buf = [SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_TOKEN, pvBuffer: std::ptr::null_mut() }];
                let mut out_desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: out_buf.as_mut_ptr() };
                let mut in_bufs = [
                    SecBuffer { cbBuffer: in_bytes.len() as u32, BufferType: SECBUFFER_TOKEN, pvBuffer: in_bytes.as_mut_ptr().cast() },
                    SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                ];
                let in_desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 2, pBuffers: in_bufs.as_mut_ptr() };
                let mut out_flags = 0u32;
                let status = unsafe {
                    InitializeSecurityContextW(
                        Some(&creds),
                        if have_ctx { Some(&ctx) } else { None },
                        Some(target.as_ptr()),
                        flags,
                        0,
                        SECURITY_NATIVE_DREP,
                        if have_ctx { Some(&in_desc) } else { None },
                        0,
                        Some(&mut ctx),
                        Some(&mut out_desc),
                        &mut out_flags,
                        None,
                    )
                };
                if status == SEC_E_OK || status == SEC_I_CONTINUE_NEEDED {
                    have_ctx = true;
                    if !out_buf[0].pvBuffer.is_null() && out_buf[0].cbBuffer > 0 {
                        let token = unsafe { std::slice::from_raw_parts(out_buf[0].pvBuffer as *const u8, out_buf[0].cbBuffer as usize) };
                        let write_res = socket.write_all(token);
                        unsafe {
                            let _ = FreeContextBuffer(out_buf[0].pvBuffer);
                        }
                        write_res?;
                    } else if !out_buf[0].pvBuffer.is_null() {
                        unsafe {
                            let _ = FreeContextBuffer(out_buf[0].pvBuffer);
                        }
                    }
                    if in_bufs[1].BufferType == SECBUFFER_EXTRA && in_bufs[1].cbBuffer > 0 {
                        let extra = in_bufs[1].cbBuffer as usize;
                        let keep_from = in_bytes.len().saturating_sub(extra);
                        in_bytes.drain(..keep_from);
                    } else if have_ctx {
                        in_bytes.clear();
                    }
                    if status == SEC_E_OK {
                        return Ok(());
                    }
                    if in_bytes.is_empty() {
                        let mut tmp = [0u8; 8192];
                        let n = socket.read(&mut tmp)?;
                        if n == 0 {
                            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "server closed connection during TLS handshake"));
                        }
                        in_bytes.extend_from_slice(&tmp[..n]);
                    }
                } else if status == SEC_E_INCOMPLETE_MESSAGE {
                    let mut tmp = [0u8; 8192];
                    let n = socket.read(&mut tmp)?;
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "server closed connection during TLS handshake"));
                    }
                    in_bytes.extend_from_slice(&tmp[..n]);
                } else {
                    if !out_buf[0].pvBuffer.is_null() {
                        unsafe {
                            let _ = FreeContextBuffer(out_buf[0].pvBuffer);
                        }
                    }
                    return Err(io::Error::other(format!("TLS handshake failed (0x{:08X})", status.0 as u32)));
                }
            }
        })();

        if let Err(e) = handshake {
            unsafe {
                if have_ctx {
                    let _ = DeleteSecurityContext(&ctx);
                }
                let _ = FreeCredentialsHandle(&creds);
            }
            return Err(e);
        }

        let mut sizes = SecPkgContext_StreamSizes::default();
        let queried = unsafe { QueryContextAttributesW(&ctx, SECPKG_ATTR_STREAM_SIZES, (&mut sizes as *mut SecPkgContext_StreamSizes).cast::<c_void>()) };
        if let Err(e) = queried {
            unsafe {
                let _ = DeleteSecurityContext(&ctx);
                let _ = FreeCredentialsHandle(&creds);
            }
            return Err(io::Error::other(format!("TLS stream sizes failed: {}", e.message())));
        }
        let cap = sizes.cbHeader as usize + sizes.cbMaximumMessage as usize + sizes.cbTrailer as usize;
        Ok(Self { socket, creds, ctx, sizes, enc_buf: in_bytes, dec_buf: Vec::new(), dec_pos: 0, tx_buf: Vec::with_capacity(cap) })
    }

    pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.socket.set_read_timeout(dur)
    }

    pub fn shutdown(&self) -> io::Result<()> {
        self.socket.shutdown(Shutdown::Both)
    }

    /// Returns `true` without blocking when decrypted bytes, buffered ciphertext, or
    /// incoming TCP bytes are immediately available to read.
    pub fn has_pending(&self) -> bool {
        if self.dec_pos < self.dec_buf.len() || !self.enc_buf.is_empty() {
            return true;
        }
        if self.socket.set_nonblocking(true).is_err() {
            return false;
        }
        let mut peek = [0u8; 1];
        let ready = matches!(self.socket.peek(&mut peek), Ok(n) if n > 0);
        let _ = self.socket.set_nonblocking(false);
        ready
    }
}

impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.dec_pos < self.dec_buf.len() {
                let avail = &self.dec_buf[self.dec_pos..];
                let n = avail.len().min(buf.len());
                buf[..n].copy_from_slice(&avail[..n]);
                self.dec_pos += n;
                if self.dec_pos == self.dec_buf.len() {
                    self.dec_buf.clear();
                    self.dec_pos = 0;
                }
                return Ok(n);
            }
            if !self.enc_buf.is_empty() {
                let mut bufs = [
                    SecBuffer { cbBuffer: self.enc_buf.len() as u32, BufferType: SECBUFFER_DATA, pvBuffer: self.enc_buf.as_mut_ptr().cast() },
                    SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                    SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                    SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                ];
                let mut desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 4, pBuffers: bufs.as_mut_ptr() };
                let status = unsafe { DecryptMessage(&self.ctx, &mut desc, 0, None) };
                if status == SEC_E_OK {
                    let mut extra: Option<(usize, usize)> = None;
                    let base = self.enc_buf.as_ptr() as usize;
                    for b in &bufs {
                        if b.BufferType == SECBUFFER_DATA && !b.pvBuffer.is_null() && b.cbBuffer > 0 {
                            let plain = unsafe { std::slice::from_raw_parts(b.pvBuffer as *const u8, b.cbBuffer as usize) };
                            self.dec_buf.extend_from_slice(plain);
                        } else if b.BufferType == SECBUFFER_EXTRA && !b.pvBuffer.is_null() && b.cbBuffer > 0 {
                            let off = (b.pvBuffer as usize).saturating_sub(base);
                            extra = Some((off, b.cbBuffer as usize));
                        }
                    }
                    match extra {
                        Some((off, len)) if off + len <= self.enc_buf.len() => {
                            self.enc_buf.copy_within(off..off + len, 0);
                            self.enc_buf.truncate(len);
                        }
                        _ => self.enc_buf.clear(),
                    }
                    if !self.dec_buf.is_empty() {
                        continue;
                    }
                } else if status == SEC_I_CONTEXT_EXPIRED {
                    self.enc_buf.clear();
                    return Ok(0);
                } else if status == SEC_I_RENEGOTIATE {
                    return Err(io::Error::other("TLS renegotiation is not supported"));
                } else if status != SEC_E_INCOMPLETE_MESSAGE {
                    return Err(io::Error::other(format!("TLS decrypt failed (0x{:08X})", status.0 as u32)));
                }
            }
            let mut tmp = [0u8; 8192];
            let n = self.socket.read(&mut tmp)?;
            if n == 0 {
                return Ok(0);
            }
            self.enc_buf.extend_from_slice(&tmp[..n]);
        }
    }
}

impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let max_msg = self.sizes.cbMaximumMessage as usize;
        let take = chunk_plain_len(buf.len(), max_msg);
        let hdr = self.sizes.cbHeader as usize;
        let trl = self.sizes.cbTrailer as usize;
        self.tx_buf.resize(hdr + take + trl, 0);
        self.tx_buf[hdr..hdr + take].copy_from_slice(&buf[..take]);
        let mut bufs = [
            SecBuffer { cbBuffer: hdr as u32, BufferType: SECBUFFER_STREAM_HEADER, pvBuffer: self.tx_buf.as_mut_ptr().cast() },
            SecBuffer { cbBuffer: take as u32, BufferType: SECBUFFER_DATA, pvBuffer: unsafe { self.tx_buf.as_mut_ptr().add(hdr) }.cast() },
            SecBuffer { cbBuffer: trl as u32, BufferType: SECBUFFER_STREAM_TRAILER, pvBuffer: unsafe { self.tx_buf.as_mut_ptr().add(hdr + take) }.cast() },
            SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
        ];
        let mut desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 4, pBuffers: bufs.as_mut_ptr() };
        let status = unsafe { EncryptMessage(&self.ctx, 0, &mut desc, 0) };
        if status != SEC_E_OK {
            return Err(io::Error::other(format!("TLS encrypt failed (0x{:08X})", status.0 as u32)));
        }
        let total = bufs[0].cbBuffer as usize + bufs[1].cbBuffer as usize + bufs[2].cbBuffer as usize;
        self.socket.write_all(&self.tx_buf[..total])?;
        Ok(take)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

impl Drop for TlsStream {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteSecurityContext(&self.ctx);
            let _ = FreeCredentialsHandle(&self.creds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_plain_chunking_respects_record_limit() {
        assert_eq!(chunk_plain_len(100, 16_384), 100);
        assert_eq!(chunk_plain_len(40_000, 16_384), 16_384);
        assert_eq!(chunk_plain_len(5, 0), 1);
    }
}
