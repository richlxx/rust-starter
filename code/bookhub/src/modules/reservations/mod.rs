//! 预约模块：无可借副本时排队，归还后按先来后到分配待取名额并限期取书。

pub mod dto;
pub mod handler;
pub mod model;
pub mod repo;
pub mod routes;
pub mod service;
