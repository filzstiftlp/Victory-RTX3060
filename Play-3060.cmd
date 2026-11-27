@echo off
rem Starts the title with this fork's settings for the RTX 3060 laptop (scripts\play-3060.ps1; what they are
rem and why is at its top). Options go on: Play-3060.cmd -Dlss quality
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-3060.ps1" %*
if errorlevel 1 pause
