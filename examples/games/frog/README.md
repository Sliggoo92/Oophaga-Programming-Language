# Frog Catch

A small game written in Oophaga using raylib 5.5.
Arrows or A/D move, R restarts, Esc quits. Catch flies, avoid wasps.

## Linux (the setup that was tested)

Install the build packages (Ubuntu names):

    sudo apt install gcc make git libgl1-mesa-dev libx11-dev libxrandr-dev libxinerama-dev libxcursor-dev libxi-dev

Build raylib as a shared library:

    git clone --depth 1 --branch 5.5 https://github.com/raysan5/raylib.git
    cd raylib/src
    make PLATFORM=PLATFORM_DESKTOP RAYLIB_LIBTYPE=SHARED
    sudo make install RAYLIB_LIBTYPE=SHARED
    sudo ldconfig

Then, from the Oophaga project folder:

    cargo run --release -- run examples/games/frog/frog.ooph

`run ... -- demo` lets the computer play for 8 seconds. It saves 120 `frame_*.png` pictures
in the current folder.

The game uses `import "raylib.h" as rl;`, so there is nothing else to declare or link.

## Windows and macOS (untested)

The compiler finds raylib through `pkg-config`, which the MSYS2 (MinGW) and Homebrew packages provide.
If the header or library is not found, set `OOFLAGS`, for example on macOS
`OOFLAGS="-I$(brew --prefix)/include -L$(brew --prefix)/lib"`.
