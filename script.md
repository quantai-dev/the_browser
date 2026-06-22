# Part 1: Unboxing & Setup - Talking Points
## Raspberry Pi 5 AI Agent Series

**Video Title:** Part 1 – Unboxing & Full Setup: Seeed Studio Raspberry Pi 5 16GB Kit  
**Target Runtime:** 4:30  
**Tone:** Informative, straightforward, casual but clear

---

## [0:00 – 0:30] Introduction

- Welcome to a 4-part series building an AI agent on a Raspberry Pi 5
- This is Part 1: Unboxing and initial setup
- Using the Seeed Studio 16GB kit (board, case, power supply, pre-loaded 128GB SD)
- By the end of this video, you'll have a working Pi desktop ready for software installation
- The goal: Build a local AI agent that can automate tasks without cloud dependency

---

## [0:30 – 1:00] What's in the Kit

**Visual:** Lay out all components on table, pick up each item

- Seeed Studio Raspberry Pi 5 16GB kit contents:
  - Pi 5 board with 16GB RAM (important for running local AI models)
  - Official Raspberry Pi case with cooling
  - 27W USB-C power supply (required for stable Pi 5 operation)
  - 128GB microSD card with Raspberry Pi OS pre-installed
- You supply: monitor, micro HDMI cable, keyboard, mouse
- The 16GB model is currently the most capable Pi for memory-intensive AI workloads

---

## [1:00 – 1:30] Step 1: Install the microSD Card

**Visual:** Close-up of underside of board, card insertion

- Locate the card slot on the underside of the board
- Insert 128GB card until it clicks into place
- Card comes pre-flashed with 64-bit Raspberry Pi OS (saves time, no need to use Imager)
- 64-bit OS required for AI software that needs large memory addressing

---

## [1:30 – 2:00] Step 2: Assemble the Case

**Visual:** Hands snapping case together, finished product spin

- Align Pi board with case bottom (ports should match cutouts)
- If using active cooler version, ensure thermal pad contacts processor
- Snap top cover on
- Case provides passive cooling and physical protection for the board
- Proper cooling matters: AI workloads can stress the CPU for extended periods

---

## [2:00 – 2:30] Step 3: Connect Peripherals

**Visual:** Cable connections, port close-ups

- Micro HDMI cable to Port 0 (port closest to USB-C power input)
- Keyboard and mouse to USB 3.0 ports (blue connectors)
- Ethernet cable optional (Wi-Fi setup available during first boot)
- Note: We'll remove these peripherals in Part 2 when we configure headless access

---

## [2:30 – 3:15] Step 4: Power On and First Boot

**Visual:** Plug in power, LED indicators, monitor showing boot sequence

- Connect 27W power supply
- Red LED indicates power; green LED indicates SD card activity
- First boot takes 1-2 minutes as OS expands to fill the 128GB card
- Follow on-screen wizard: set country, language, timezone, Wi-Fi credentials, create username/password
- **Tip:** Choose a username you'll remember—you'll use it for SSH in Part 2

---

## [3:15 – 3:45] Verify the System

**Visual:** Terminal open, typing commands

- Open Terminal from the menu
- Run `neofetch` to verify hardware
- Confirm 16GB RAM is recognized
- Check that filesystem shows ~120GB available (full card size)
- Optional: Run `sudo apt update` to check network connectivity
- System is now ready for Part 2

---

## [3:45 – 4:30] Summary and Next Steps

**Visual:** Wide shot of running Pi, you at desk

- Part 1 complete: Hardware assembled, OS running, system verified
- What we built: A functional Raspberry Pi 5 with 16GB RAM and active cooling
- Part 2 will cover: SSH configuration, headless setup, system updates, and security hardening
- Part 3-4 will cover: Installing the AI agent software (OpenClaw) and configuration
- Subscribe or follow for the series continuation

---

## Technical Notes for Filming

- **Terminal font:** Increase to 16pt or larger before running `neofetch` so "16GB" is readable on mobile screens
- **Lighting:** Ensure LED indicators are visible when powering on
- **Audio:** No music needed under voiceover—clear instruction is priority
- **Pacing:** Pause briefly between major steps to allow for b-roll or editing cuts
- **End card:** Simple text overlay: "Part 2: SSH & Headless Configuration"
