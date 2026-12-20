"""Draws a screen that looks like an ordinary app window, with targets at known places.

The picture is 1280x800, which ClawDive sends to a model unscaled, so a
position the model names is a position in this picture.
"""
import json
import sys

from PIL import Image, ImageDraw, ImageFont

W, H = 1280, 800
out = sys.argv[1]
font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
bold_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"


def font(size, bold=False):
    return ImageFont.truetype(bold_path if bold else font_path, size)


image = Image.new("RGB", (W, H), (236, 236, 240))
draw = ImageDraw.Draw(image)
targets = {}

# Menu bar and window chrome.
draw.rectangle([0, 0, W, 24], fill=(250, 250, 250))
for i, name in enumerate(["Mailroom", "File", "Edit", "View", "Message", "Window", "Help"]):
    draw.text((16 + i * 78, 5), name, fill=(20, 20, 20), font=font(13, bold=(i == 0)))
draw.text((W - 120, 5), "Sun 20 Dec 22:41", fill=(40, 40, 40), font=font(12))

win = (60, 48, 1220, 760)
draw.rounded_rectangle(win, radius=10, fill=(255, 255, 255), outline=(190, 190, 196))
draw.rectangle([win[0], win[1] + 36, win[2], win[1] + 37], fill=(215, 215, 220))
for i, colour in enumerate([(255, 95, 87), (254, 188, 46), (40, 200, 64)]):
    draw.ellipse([78 + i * 20, 60, 90 + i * 20, 72], fill=colour)
draw.text((560, 58), "Mailroom: Inbox", fill=(60, 60, 60), font=font(13, bold=True))

# A small close box at the far right of the title bar.
close = (1186, 58, 1202, 74)
draw.rectangle(close, outline=(120, 120, 120))
draw.line([close[0] + 4, close[1] + 4, close[2] - 4, close[3] - 4], fill=(90, 90, 90), width=2)
draw.line([close[0] + 4, close[3] - 4, close[2] - 4, close[1] + 4], fill=(90, 90, 90), width=2)
targets["the small close box (an x) at the right end of the window's title bar"] = close

# Toolbar.
x = 80
for name, fill, text in [
    ("New", (245, 245, 247), (30, 30, 30)),
    ("Reply", (245, 245, 247), (30, 30, 30)),
    ("Save", (245, 245, 247), (30, 30, 30)),
    ("Export", (245, 245, 247), (30, 30, 30)),
    ("Delete", (255, 236, 236), (170, 30, 30)),
]:
    width = 30 + int(draw.textlength(name, font=font(13)))
    box = (x, 96, x + width, 124)
    draw.rounded_rectangle(box, radius=6, fill=fill, outline=(200, 200, 206))
    draw.text((x + 15, 102), name, fill=text, font=font(13))
    if name in ("Save", "Delete"):
        targets[f"the {name} button in the toolbar"] = box
    x += width + 10

# Search field at the right of the toolbar.
search = (900, 96, 1200, 124)
draw.rounded_rectangle(search, radius=6, fill=(248, 248, 250), outline=(200, 200, 206))
draw.text((912, 102), "Search mail", fill=(150, 150, 156), font=font(13))
targets["the Search mail field"] = search

# Sidebar.
draw.rectangle([60, 136, 250, 760], fill=(246, 246, 249))
for i, (name, count) in enumerate([("Inbox", "12"), ("Drafts", "3"), ("Sent", ""), ("Archive", ""), ("Spam", "41"), ("Trash", "")]):
    y = 150 + i * 34
    if name == "Inbox":
        draw.rounded_rectangle([70, y - 4, 240, y + 22], radius=6, fill=(220, 232, 255))
    draw.text((86, y), name, fill=(30, 30, 30), font=font(14))
    if count:
        draw.text((212, y + 1), count, fill=(110, 110, 120), font=font(12))
    if name in ("Drafts", "Archive"):
        targets[f"{name} in the sidebar"] = (70, y - 4, 240, y + 22)

# Message list.
rows = [
    ("Tracy Alloway", "Notes for Thursday's episode", "09:14"),
    ("Finance team", "Invoice 2026-118 is overdue", "08:52"),
    ("Joe Weisenthal", "Re: transcript corrections", "Yesterday"),
    ("GitHub", "[clawdive] CI passed on main", "Yesterday"),
    ("Swisscom", "Ihre Rechnung für Dezember", "18 Dec"),
    ("Mara Lindqvist", "Lunch on Friday?", "18 Dec"),
]
for i, (sender, subject, when) in enumerate(rows):
    y = 150 + i * 52
    draw.line([262, y + 44, 700, y + 44], fill=(228, 228, 232))
    draw.text((270, y), sender, fill=(20, 20, 20), font=font(14, bold=True))
    draw.text((270, y + 20), subject, fill=(90, 90, 96), font=font(13))
    draw.text((640, y + 2), when, fill=(130, 130, 136), font=font(11))
    if sender == "Finance team":
        targets["the message from Finance team in the list"] = (262, y - 6, 700, y + 44)
draw.line([708, 136, 708, 760], fill=(220, 220, 226))

# Reading pane: a sign-in card, as a mail client shows for a new account.
draw.text((740, 160), "Add another account", fill=(20, 20, 20), font=font(18, bold=True))
draw.text((740, 204), "Email", fill=(90, 90, 96), font=font(12))
email = (740, 222, 1160, 252)
draw.rounded_rectangle(email, radius=5, fill=(255, 255, 255), outline=(190, 190, 198))
draw.text((750, 229), "name@example.com", fill=(170, 170, 176), font=font(13))
targets["the Email field"] = email
draw.text((740, 270), "Password", fill=(90, 90, 96), font=font(12))
draw.rounded_rectangle((740, 288, 1160, 318), radius=5, fill=(255, 255, 255), outline=(190, 190, 198))
box = (740, 340, 756, 356)
draw.rectangle(box, fill=(255, 255, 255), outline=(120, 120, 130))
draw.text((766, 340), "Remember me", fill=(40, 40, 40), font=font(13))
targets["the Remember me checkbox"] = (box[0] - 2, box[1] - 2, box[2] + 2, box[3] + 2)
link = "Forgot password?"
draw.text((1030, 340), link, fill=(0, 102, 204), font=font(13))
targets["the Forgot password? link"] = (1030, 338, 1030 + int(draw.textlength(link, font=font(13))), 358)
cancel = (980, 392, 1060, 422)
draw.rounded_rectangle(cancel, radius=6, fill=(245, 245, 247), outline=(200, 200, 206))
draw.text((996, 399), "Cancel", fill=(30, 30, 30), font=font(13))
signin = (1072, 392, 1160, 422)
draw.rounded_rectangle(signin, radius=6, fill=(0, 113, 227))
draw.text((1088, 399), "Sign in", fill=(255, 255, 255), font=font(13, bold=True))
targets["the Sign in button"] = signin

image.save(out)
json.dump({name: list(box) for name, box in targets.items()}, open(out + ".targets.json", "w"), indent=1)
print(len(targets), "targets")
