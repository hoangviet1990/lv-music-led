@echo off
rem Flash LV Music LED firmware to ESP32-C3 and open the serial log monitor.
rem Author: LE HOANG VIET
cd /d %~dp0firmware
cargo run --release
pause
