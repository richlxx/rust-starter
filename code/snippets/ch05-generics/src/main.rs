use anyhow::{Context, Result, bail};
use ch05_generics::{parse_score, top_words};

fn main() -> Result<()> {
    let text = "the quick brown fox jumps over the lazy dog the end";
    for (word, count) in top_words(text, 3) {
        println!("{word:>5} × {count}");
    }

    // anyhow 适合应用层：给任意错误附加上下文，一处向上传播
    let score = parse_score("88").context("解析分数失败")?;
    println!("score = {score}");

    if score < 60 {
        bail!("分数 {score} 未及格");
    }
    Ok(())
}
