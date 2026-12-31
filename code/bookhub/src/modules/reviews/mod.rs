//! 评论与评分模块：每人对每本书一条评价，写入时同步维护图书评分聚合。

pub mod dto;
pub mod handler;
pub mod model;
pub mod repo;
pub mod routes;
pub mod service;
