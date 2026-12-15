//! 同步的房间与协议逻辑。时间、密码学随机源和 I/O 由宿主提供。

mod invite;
pub mod protocol;
pub mod room;

pub use invite::{Invite, InviteError};
