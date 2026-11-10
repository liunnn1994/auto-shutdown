// 构建脚本：将 assets/app.ico 嵌入 Windows 可执行文件资源，
// 使打包后的 exe 在资源管理器/任务栏/快捷方式中显示程序图标。
//
// 程序以普通用户运行，自启动使用任务计划程序。
#[path = "build/key_config.rs"]
mod key_config;

fn main() {
    println!("cargo:rerun-if-changed=.env.local");
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let config = std::fs::read_to_string(root.join(".env.local"))
        .expect("需要本地 .env.local；参照 .env.example 配置 AUTO_SHUTDOWN_RADIO_KEY");
    let key = key_config::parse(&config).unwrap_or_else(|error| panic!("{error}"));
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("radio_key.rs"), format!("pub const RADIO_KEY: [u8; 32] = {key:?};\n"))
        .expect("无法生成构建密钥");

    // 图标缺失时给出提示而不中断构建
    let icon = std::path::Path::new("assets/app.ico");
    if icon.exists() {
        println!("cargo:rerun-if-changed=assets/app.ico");
        if let Err(e) = winresource::WindowsResource::new().set_icon("assets/app.ico").compile() {
            println!("cargo:warning=嵌入图标失败: {e}");
        }
    }
}
