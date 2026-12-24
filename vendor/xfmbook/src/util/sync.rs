// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
pub trait SendAndSync: Send + Sync {}
impl<A: Send + Sync> SendAndSync for A {}
