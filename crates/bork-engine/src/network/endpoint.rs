use bork_core::room::Delivery;
use bytes::Bytes;
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;
use tokio::net::UdpSocket;

struct Datagram {
    to: SocketAddr,
    packet: Bytes,
    delivery: Delivery,
}

impl Datagram {
    fn expired(&self, now: Instant) -> bool {
        match self.delivery {
            Delivery::Voice(end) | Delivery::Microphone(end) | Delivery::Video(end) => now >= end,
            _ => false,
        }
    }
}

pub(crate) struct Endpoint {
    pub socket: UdpSocket,
    pub addr: SocketAddr,
    queues: [VecDeque<Datagram>; 4],
    pub dropped: u64,
    pub predictions: u64,
}

impl Endpoint {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        let domain = Domain::for_address(addr);
        let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        if addr.is_ipv6() {
            socket.set_only_v6(!addr.ip().is_unspecified())?;
        }
        socket.set_nonblocking(true)?;
        let _ = socket.set_recv_buffer_size(4 << 20);
        let _ = socket.set_send_buffer_size(2 << 20);
        socket.bind(&addr.into())?;
        let socket = UdpSocket::from_std(socket.into())?;
        let addr = socket.local_addr()?;
        Ok(Self {
            socket,
            addr,
            queues: Default::default(),
            dropped: 0,
            predictions: 0,
        })
    }

    pub fn pending(&self) -> bool {
        self.queues.iter().any(|q| !q.is_empty())
    }

    pub fn enqueue(&mut self, mut to: SocketAddr, packet: Bytes, delivery: Delivery) {
        let (index, cap) = match delivery {
            Delivery::Voice(_) | Delivery::Microphone(_) => (0, 1024),
            Delivery::Control => (1, 4096),
            Delivery::Video(_) => (2, 8192),
            Delivery::Low | Delivery::Prediction => (3, 1024),
        };
        let q = &mut self.queues[index];
        if q.len() >= cap {
            self.dropped += 1;
            if index > 0 {
                return;
            }
            q.pop_front();
        }
        if matches!(delivery, Delivery::Prediction) {
            self.predictions += 1;
        }
        if self.addr.is_ipv6()
            && let IpAddr::V4(ip) = to.ip()
        {
            to.set_ip(ip.to_ipv6_mapped().into());
        }
        q.push_back(Datagram {
            to,
            packet,
            delivery,
        });
    }

    pub fn mute(&mut self) {
        self.queues[0].retain(|d| !matches!(d.delivery, Delivery::Microphone(_)));
    }

    pub fn clear_screen(&mut self, stream: [u8; 16]) {
        for index in [0, 2] {
            self.queues[index].retain(|d| d.packet.get(5..21) != Some(stream.as_slice()));
        }
    }

    pub fn clear(&mut self) {
        for queue in &mut self.queues {
            queue.clear();
        }
    }

    pub fn flush(&mut self) {
        // 每次唤醒保留控制包的份额，同时限制屏幕和文件对发送线程的占用。
        for (q, budget) in self.queues.iter_mut().zip([32, 16, 32, 8]) {
            for _ in 0..budget {
                let Some(d) = q.front() else {
                    break;
                };
                if d.expired(Instant::now()) {
                    self.dropped += 1;
                } else if let Err(err) = self.socket.try_send_to(&d.packet, d.to) {
                    if err.kind() == io::ErrorKind::WouldBlock {
                        return;
                    }
                    self.dropped += 1;
                }
                q.pop_front();
            }
        }
    }
}
