//! 动画帧清单。
//!
//! 这些帧由 `assets/videos/<小妖>.mp4`（每段 10 秒、24fps、960×960）用
//! `scripts/extract_frames.sh` 以 2fps 抽取并缩放到 260×260，得到每只小妖
//! 20 帧、覆盖完整 10 秒表演循环。界面以约 7fps 循环播放（见 `Assets::frame`）。
//!
//! 缺少某一帧时不要在这里加 `include_bytes!`（编译会直接失败），
//! 而是把它从清单里去掉——`Assets::load` 会自动跳过加载失败的帧，
//! 该小妖的动画降级为静态立绘，界面不会崩。

pub static FRAMES_DUJIAO: &[&[u8]] = &[
    include_bytes!("../../assets/frames-dujiao/f01.png"),
    include_bytes!("../../assets/frames-dujiao/f02.png"),
    include_bytes!("../../assets/frames-dujiao/f03.png"),
    include_bytes!("../../assets/frames-dujiao/f04.png"),
    include_bytes!("../../assets/frames-dujiao/f05.png"),
    include_bytes!("../../assets/frames-dujiao/f06.png"),
    include_bytes!("../../assets/frames-dujiao/f07.png"),
    include_bytes!("../../assets/frames-dujiao/f08.png"),
    include_bytes!("../../assets/frames-dujiao/f09.png"),
    include_bytes!("../../assets/frames-dujiao/f10.png"),
    include_bytes!("../../assets/frames-dujiao/f11.png"),
    include_bytes!("../../assets/frames-dujiao/f12.png"),
    include_bytes!("../../assets/frames-dujiao/f13.png"),
    include_bytes!("../../assets/frames-dujiao/f14.png"),
    include_bytes!("../../assets/frames-dujiao/f15.png"),
    include_bytes!("../../assets/frames-dujiao/f16.png"),
    include_bytes!("../../assets/frames-dujiao/f17.png"),
    include_bytes!("../../assets/frames-dujiao/f18.png"),
    include_bytes!("../../assets/frames-dujiao/f19.png"),
    include_bytes!("../../assets/frames-dujiao/f20.png"),
];

pub static FRAMES_BAIBU: &[&[u8]] = &[
    include_bytes!("../../assets/frames-baibu/f01.png"),
    include_bytes!("../../assets/frames-baibu/f02.png"),
    include_bytes!("../../assets/frames-baibu/f03.png"),
    include_bytes!("../../assets/frames-baibu/f04.png"),
    include_bytes!("../../assets/frames-baibu/f05.png"),
    include_bytes!("../../assets/frames-baibu/f06.png"),
    include_bytes!("../../assets/frames-baibu/f07.png"),
    include_bytes!("../../assets/frames-baibu/f08.png"),
    include_bytes!("../../assets/frames-baibu/f09.png"),
    include_bytes!("../../assets/frames-baibu/f10.png"),
    include_bytes!("../../assets/frames-baibu/f11.png"),
    include_bytes!("../../assets/frames-baibu/f12.png"),
    include_bytes!("../../assets/frames-baibu/f13.png"),
    include_bytes!("../../assets/frames-baibu/f14.png"),
    include_bytes!("../../assets/frames-baibu/f15.png"),
    include_bytes!("../../assets/frames-baibu/f16.png"),
    include_bytes!("../../assets/frames-baibu/f17.png"),
    include_bytes!("../../assets/frames-baibu/f18.png"),
    include_bytes!("../../assets/frames-baibu/f19.png"),
    include_bytes!("../../assets/frames-baibu/f20.png"),
];

pub static FRAMES_YAGUAI: &[&[u8]] = &[
    include_bytes!("../../assets/frames-yaguai/f01.png"),
    include_bytes!("../../assets/frames-yaguai/f02.png"),
    include_bytes!("../../assets/frames-yaguai/f03.png"),
    include_bytes!("../../assets/frames-yaguai/f04.png"),
    include_bytes!("../../assets/frames-yaguai/f05.png"),
    include_bytes!("../../assets/frames-yaguai/f06.png"),
    include_bytes!("../../assets/frames-yaguai/f07.png"),
    include_bytes!("../../assets/frames-yaguai/f08.png"),
    include_bytes!("../../assets/frames-yaguai/f09.png"),
    include_bytes!("../../assets/frames-yaguai/f10.png"),
    include_bytes!("../../assets/frames-yaguai/f11.png"),
    include_bytes!("../../assets/frames-yaguai/f12.png"),
    include_bytes!("../../assets/frames-yaguai/f13.png"),
    include_bytes!("../../assets/frames-yaguai/f14.png"),
    include_bytes!("../../assets/frames-yaguai/f15.png"),
    include_bytes!("../../assets/frames-yaguai/f16.png"),
    include_bytes!("../../assets/frames-yaguai/f17.png"),
    include_bytes!("../../assets/frames-yaguai/f18.png"),
    include_bytes!("../../assets/frames-yaguai/f19.png"),
    include_bytes!("../../assets/frames-yaguai/f20.png"),
];
