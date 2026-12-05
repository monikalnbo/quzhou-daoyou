//! 体积基线：与探针同样的编译设置，但不依赖任何拼音库。
//! 两个 exe 的大小差 ≈ 纯 Rust 拼音库 + 内嵌词库的静态增量。
fn main() {
    println!("baseline");
}
