// A small tool with one command at its root.
module example.com/tools/linkcheck/v2

go 1.21

toolchain go1.22.4

require golang.org/x/net v0.26.0

exclude golang.org/x/net v0.20.0
