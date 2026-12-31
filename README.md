# Vines

**What does this LabVIEW project need?** Open a project folder in Vines and it shows which LabVIEW opens it, which add-ons to install, what is missing, and what calls what. It reads the files directly, so you do not need LabVIEW, and it never changes them.

![The Libraries view of JKI State Machine Objects, with every link of the SMO class lit up](docs/libraries.png)

`vines.exe` is one file. It needs no installer, browser or internet connection. Get it from [Releases](https://github.com/zeshanabdullah10/Vines/releases).

## Start

Double-click `vines.exe`, then drop a project folder on the window or press **Open project folder**. It is not signed, so Windows may ask before the first run (More info, Run anyway).

| View | What it is for |
| --- | --- |
| **Libraries** | One line for each library or folder. Whatever calls stands left of, or above, what it calls. Large projects open here. |
| **All files** | Every file, inside its library. Small projects open here. |
| **Trace** | One column per call, from the start of the project to the file you picked. |
| **Table** | Every file in a list you can sort and filter. |

Click anything and only its wires appear, while the rest fades. Nothing on the map moves. The strip at the bottom reads the same way: what uses it, the file, what it uses. On the left is what to install and what to fix; click a line to see the files on the map.

| Key | |
| --- | --- |
| Ctrl+O, F5 | Open, read again |
| Ctrl+F | Find a file |
| Ctrl+1 to 4 | Change the view |
| Enter | Trace the selected file |
| Alt+Left, Alt+Right | Back, forward |
| F, wheel, drag | Whole map, zoom, move |

| Three files are missing, and who needs them | One step per call, down to the file you picked |
| --- | --- |
| ![](docs/missing.png) | ![](docs/trace.png) |

The screenshots show [JKI State Machine Objects](https://github.com/JKISoftware/JKI-State-Machine-Objects), an open-source LabVIEW project.

## Build it

You need [Rust](https://rustup.rs).

```
cargo build --release
```

That makes `target/release/vines` (the window) and `target/release/vines-cli`.

## Command line

`vines-cli.exe` answers the same questions in a terminal and in CI.

```
> vines-cli "Motor Test Bench"

Motor Test Bench  40 files in 2 ms
Not ready: 2 files are missing. Needs LabVIEW 2024 or newer and 8 add-ons.

Install first
  NI-DAQmx                           NI Package Manager, used by 2
  DQMH Framework                     VI Package Manager, used by 4
  ...
```

### Commands

| Command | What it answers |
| --- | --- |
| `vines-cli [folder]` | What does this need, and what is wrong with it? |
| `vines-cli why Main.vi "Parse Reply.vi"` | Why does opening this load that? |
| `vines-cli impact Config.ctl` | What could break if I change this? |
| `vines-cli uses "Send Command.vi"` | Who calls this? |
| `vines-cli tree Main.vi` | What does this load? |
| `vines-cli heavy` | Which files drag in the most others? |
| `vines-cli cycles` | Which libraries need each other, and through which exact call? |
| `vines-cli needs` | A Requirements section for your README |
| `vines-cli graph --as mermaid` | A library graph (also `dot`, `csv`) |
| `vines-cli check` | Did anyone break our rules? Exit code 1 if so |
| `vines-cli diff main` | What did this branch add or remove? |

`--labview auto` also checks the LabVIEW on this PC, including drivers in `LVAddons`, and follows dependencies into it. Use `--labview 2024` or `--labview 2024-32` to choose one.

A folder can also be a `.zip` or a `.vip`.

### Rules for CI

`vines-cli check --init` writes a `vines.conf`:

```
fail = errors, breakpoint, library-cycle
max-labview = 2024
allow-package = OpenG *, DQMH Framework, NI-DAQmx
deny = Drivers/** -> Modules/**
```

- `--baseline known.txt` records today's problems on the first run. Later runs only fail on new ones.
- `--sarif out.sarif` shows findings on GitHub pull requests.

### Name your own toolkits

Put a `vines-packages.txt` in the project folder:

```
<vilib>/Acme | Acme Motion Library | vipm | acme_lib_motion
=acmecan.dll | Acme CAN driver | other
```

The built-in list is in [`core/src/packages.txt`](core/src/packages.txt).

## How it works

A VI is a container of tagged blocks. Four of them (`LIvi`, `LIbd`, `LIfp`, `LIds`) are link tables: every subVI, type definition, class, DLL, .NET assembly and shared variable, with its stored path. Each table starts with a record count, so Vines knows whether it read all of it. Compiled code is never touched and nothing is run.

Malleable and Express VIs leave a private copy inside each caller. Vines opens those copies to find the real source file.

Binary TestStand sequences are a zlib stream holding a property tree and its strings. Vines reads the properties that name a code module, and skips descriptions that only mention one.

Paths are resolved as LabVIEW does it: relative to the caller, then by symbolic folder (`<vilib>`), then by searching for the same qualified name.

## How it was checked

- **Against LabVIEW.** Every `.lvproj` stores the dependency list LabVIEW worked out. Across the 210 projects in a LabVIEW 2024 install, Vines found every entry for 181 of them, and 7,640 of 8,192 entries overall. The rest come from files that install does not have (generated channel code, a renamed driver folder, an incomplete JKI project) or code that is switched off, such as Mac-only branches. Vines lists more than LabVIEW does, because LabVIEW hides the members of a class. Run it yourself: `cargo run --release --example truth -p vines-core -- "<LabVIEW folder>" "<projects folder>"`.
- **Against pylabview.** On 79 VIs, pylabview found no path that Vines missed.
- **Against a full LabVIEW 2024.** 37,124 files with 187,637 links, all of them readable, in under a second once they are in the disk cache. It named 68 files as missing. None of them exist on that PC: they are leftovers in what NI and JKI ship.
- **Against TestStand 2024.** All 166 sequence files in its public folder were read.
- **Speed.** A made-up project of 30,300 files opens in about half a second, and a typical frame takes under 2 ms. The window draws only when you do something, so it uses no processor time at rest.
- **Against damage.** Over 200,000 corrupted copies of real and generated files: no crashes.

## Limits

- **Paths built at run time are invisible.** VIs opened by name through VI Server or plugins do not appear, so treat "no callers" as a hint.
- **TestStand sequences** are read in all three formats. Only the binary one was tested on real files. Module paths that are expressions are skipped. TestStand's search directories are settings on each PC, so files found through them are listed as "not in this folder", not as missing.
- **Built EXEs and packed libraries** are checked for bitness, DLLs or version, but not opened up.
- **The window needs OpenGL 2.1 or newer.** Any PC graphics driver has it, but some remote desktops and virtual machines do not.
- **LabVIEW 7 and older** files store links differently and may be partly read.
- **The add-on list is a start.** Unknown add-ons are reported by folder name, never guessed.

## Notes

The sample project is generated in code by [`core/src/demo.rs`](core/src/demo.rs). Its files hold links and icons only, so LabVIEW cannot open them.

MIT licence. The letters are Inter, under the SIL Open Font License (`gui/assets/Inter-LICENSE.txt`). LabVIEW, NI-DAQmx and TestStand are trademarks of National Instruments. This project is not affiliated with NI. The link record names come from research by the [pylabview](https://github.com/mefistotelis/pylabview) project.
