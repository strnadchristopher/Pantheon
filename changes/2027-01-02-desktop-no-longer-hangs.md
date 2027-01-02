---
title: The desktop app stays responsive while agents work
kind: fix
where: Desktop
---
The dots that show an agent is working made the whole window redraw 144 times a second, and each redraw waited for the graphics card, so a game or an image job could freeze the app. The window now redraws a few times a second for a dot and skips a frame when the card is busy. If it ever freezes again, it writes down when and why.
