@echo off
rem The title on the RTX 3060 laptop with the smallest scene (640x360 inside, DLSS ultra performance, 1920x1080
rem out): softer, and less work for the card where the card is what a frame waits for (scripts\play-3060.ps1).
rem Whatever the F1 menu saved for DLSS, this starts at that size; Play-3060.cmd follows the menu.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-3060.ps1" -Dlss ultraperformance %*
if errorlevel 1 pause
