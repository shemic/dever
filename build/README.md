# Dever 发行构建

## 单文件 dever

Linux x86_64 的发行文件为原生可执行文件 `dever`。复制到目标机器并赋予执行权限后，即可用 `dever run` 运行项目，用 `dever build` 生成应用程序。开发者无需另装 Rust、Cargo 或链接器。当前发行在 Debian 13（glibc 2.41）上验证。构建使用 Linux 的 `/proc` 和可执行的内存文件，需有可写、可执行的临时目录。

```sh
chmod +x dever
./dever new hello
./dever run hello -- hello.greeting.greet '{"name":"Dever"}'
./dever build hello --output ./hello-app
./hello-app hello.greeting.greet '{"name":"Dever"}'
```

发布者在 Debian 13 x86_64 开发容器中用固定工具链构建。输出目录须已存在，输出文件须是新路径：

```sh
export CARGO_TARGET_DIR="$PWD/target/next-cargo"
cargo +1.95.0 build --manifest-path rust/Cargo.toml --locked --offline --release --bin dever
mkdir target/linux-x86_64
python3 build/local.py --compiler "$CARGO_TARGET_DIR/release/dever" \
  --output target/linux-x86_64/dever > target/linux-x86_64/dever.sha256
(cd target/linux-x86_64 && sha256sum -c dever.sha256)
```

Cargo 只编译 CLI；上面的 Python 命令生成可以单独分发的成品。它预编译运行库，并把标准库、编译和链接资源放入 `dever`。每次原生编译把所需资源加载到匿名内存文件，未安装工具链的机器也能构建普通 Dever 应用。前端构建脚本使用项目配置的工具。开发 Go、npm、Python Worker 时，请使用下文的平台工具包及其 SDK。跨架构构建也使用平台工具包。随文件的第三方许可声明可用 `dever --licenses` 查看；发布时同时按所带组件的条款提供相应源码或源码获取方式。

## 平台开发工具包

平台维护及交叉构建所用工具包包含源码、SDK 和完整的离线工具链。它与面向应用开发者的 `dever` 是不同的发行物。

在现有 Debian 13 x86_64 开发容器内组装，复用官方 Rust 1.95.0、Cargo vendor 和 Debian GCC/binutils。不会安装或替换系统 dever，不写用户 Cargo 配置。

```sh
python3 build/development.py --compiler target/next-cargo/release/dever \
  --work target/release-stage --output target/dever-0.0.2-linux-x86_64.tar.xz
```

work、归档及校验文件必须是新路径。包含编译器、运行库源码、标准库、SDK、Skill、离线 Cargo 依赖、Rust 和 C 编译工具及其许可证。不会复制用户 Cargo home、项目配置、业务数据或 SDK 开发依赖目录。编译器自身没有新增开放许可声明。

解压归档后从 `dever/bin/dever` 启动。启动器从自身位置设置 `DEVER_ROOT`，工具包可整体移动。目标环境需提供 Linux x86_64、glibc 2.41 以及 shell 和常规系统工具。

manifest.json 列出交付文件的相对路径、长度、SHA-256 和执行权限；归档另附 SHA-256。Cargo 保留原始 vendor 校验与依赖许可证，Rust 和 Debian 工具许可证在 toolchain/licenses。构建缓存只在首次实际构建时产生，不打入归档。

外部 Python/npm/Go 依赖按 `dever lib install` 准备原生锁及缓存；应用 build 离线使用已准备资源，解释器和动态依赖内嵌在应用产物中。需要交付这些工具和依赖时，先在独立 DEVER_HOME 中准备实际项目，再给组装命令增加 `--external-home <该目录>`。仅打包固定官方工具与 Go/npm/uv 下载缓存，不复制配置、日志、业务源码和构建缓存；缓存内的符号链接不得越出准备目录。第三方依赖的原始许可证随缓存保留，发布者仍须核对实际依赖的分发条件。

应用源码与 dever.lock、原生锁文件可以直接搬移；target 中的并发锁由构建建立，无需复制历史 target。三生态离线验证从不带 target 的源码副本构建，确保这一行为。

带外部附件的启动器在未设置 DEVER_HOME 时使用包内 external 目录；显式设置时使用指定目录，不混用两套缓存。离线能力覆盖已准备的原生锁，不能离线获取未打包的版本。验证入口为 `test/release.py` 和 `test/release_external.py`，后者用空 HOME、不可达代理和搬移后的工具链构建三种生态，并在移走项目源码后运行真实第三方处理函数。aarch64 发行和真实目标执行仍需对应环境验收。

交叉构建附件由组装时显式选择：增加 --aarch64-native <Debian 13 交叉 GCC 解包根> 与 --aarch64-std <Rust 1.95.0 的 rustlib/aarch64-unknown-linux-gnu>。两者必须同时提供；只纳入官方目标标准库、交叉 GCC/binutils、目标头文件/库及许可证，不复制旧 Dever 运行库或测试 QEMU。随包 Cargo 使用包内目标链接器，搬移后无需系统交叉工具。编译目标用 dever build 的 --target linux-aarch64，外部 Worker 的目标限制见 LANGUAGE。

可用 test/release.py 的 --aarch64-runner <QEMU 路径> 验证搬移后的离线交叉构建与仿真执行；这项结果必须标作 QEMU，不能算 aarch64 实机或 aarch64 安装包验收。
