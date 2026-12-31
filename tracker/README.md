# HTTP BitTorrent Tracker

Tracker 在 `/announce` 接受 BEP 3 的 HTTP 请求。请求的 `User-Agent` 必须以 `Bork` 开头，并带有
`info_hash`、`peer_id`、`port`、`uploaded`、`downloaded` 和 `left` 参数。
支持 `started`、`completed` 和 `stopped` 事件。

每个候选地址单独公告。Tracker 优先使用 `ip` 指定的 IPv4 或 IPv6 地址，省略时使用请求源地址。
同一 `peer_id` 可以在同一 IP 上公告多个端口。续约与 `stopped` 只影响指定的 IP 与端口。

响应使用 BEP 23 紧凑格式，IPv6 候选放在 BEP 7 的 `peers6` 中，BEP 24 的 `external ip` 返回请求源地址。
Tracker 排除请求方 `peer_id` 的全部记录，按 IP 和端口去重。`numwant=500` 可一次获取全部剩余候选。
每次请求按 `numwant` 限制返回数量。省略或指定 `-1` 时最多返回 50 个候选，指定 `0` 时不返回候选。

每个 `info_hash` 使用独立的 [SQLite Durable Object](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/#synchronous-kv-api)。
每次请求读取一次房间记录。每个房间最多存储 500 条注册，满时淘汰最久未续约的记录。
建议每 5 分钟续约。15 分钟未续约的记录会过期，即使没有后续请求，Durable Object 的定时器也会清理这些记录。

在本目录执行测试和部署命令。

```console
npm test
wrangler deploy
```
