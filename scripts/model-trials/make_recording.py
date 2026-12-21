"""Draws a recording of a person doing a task, for trying `clawdive task derive`.

Usage: make_recording.py FOLDER [--frames-only]

The task: copy the newest invoice from a ledger and mail it to accounts.
On the way the person looks at two windows that have nothing to do with
it, the screen changes once by itself, and the last click sends the mail.
A good derivation names neither of the two windows, does not write the
invoice's number into a step as if it were the same every time, and marks
the step that sends.

The folder gets one picture per second, 1280x800, and `recording.jsonl`,
the list of frames and of what the person's hands did. With --frames-only
the list is left out, and the pictures are all there is to go by.
"""
import json
import os
import sys

from PIL import Image, ImageDraw, ImageFont

W, H = 1280, 800
folder = sys.argv[1]
frames_only = "--frames-only" in sys.argv
font_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
bold_path = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"


def font(size, bold=False):
    return ImageFont.truetype(bold_path if bold else font_path, size)


def base(app, title, menus):
    """The menu bar and one window of `app`. Returns the image and its draw."""
    image = Image.new("RGB", (W, H), (236, 236, 240))
    draw = ImageDraw.Draw(image)
    draw.rectangle([0, 0, W, 24], fill=(250, 250, 250))
    for i, name in enumerate([app] + menus):
        draw.text((16 + i * 78, 5), name, fill=(20, 20, 20), font=font(13, bold=(i == 0)))
    draw.text((W - 130, 5), "Mon 21 Dec 09:12", fill=(40, 40, 40), font=font(12))
    win = (60, 48, 1220, 760)
    draw.rounded_rectangle(win, radius=10, fill=(255, 255, 255), outline=(190, 190, 196))
    draw.rectangle([win[0], win[1] + 36, win[2], win[1] + 37], fill=(215, 215, 220))
    for i, colour in enumerate([(255, 95, 87), (254, 188, 46), (40, 200, 64)]):
        draw.ellipse([78 + i * 20, 60, 90 + i * 20, 72], fill=colour)
    draw.text((540, 58), title, fill=(60, 60, 60), font=font(13, bold=True))
    return image, draw


def button(draw, x, y, name, fill=(245, 245, 247), text=(30, 30, 30)):
    width = 30 + int(draw.textlength(name, font=font(13)))
    box = (x, y, x + width, y + 28)
    draw.rounded_rectangle(box, radius=6, fill=fill, outline=(200, 200, 206))
    draw.text((x + 15, y + 6), name, fill=text, font=font(13))
    return box


def centre(box):
    return ((box[0] + box[2]) // 2, (box[1] + box[3]) // 2)


def mail_inbox(banner=None):
    image, draw = base("Mailroom", "Mailroom: Inbox", ["File", "Edit", "View", "Message", "Window", "Help"])
    spots = {"new": button(draw, 80, 96, "New")}
    button(draw, 140, 96, "Reply")
    button(draw, 212, 96, "Archive")
    rows = [
        ("Sam Keller", "Lunch on Thursday?", "08:51"),
        ("Accounts", "Reminder: send the newest invoice each Monday", "Fri"),
        ("Dana Wyss", "Minutes of the board meeting", "Thu"),
        ("IT", "Planned maintenance on Saturday", "Wed"),
    ]
    for i, (sender, subject, when) in enumerate(rows):
        y = 150 + i * 44
        draw.line([80, y + 40, 1200, y + 40], fill=(232, 232, 236))
        draw.text((90, y + 10), sender, fill=(20, 20, 20), font=font(14, bold=True))
        draw.text((300, y + 10), subject, fill=(60, 60, 60), font=font(14))
        draw.text((1130, y + 10), when, fill=(120, 120, 120), font=font(13))
    if banner:
        draw.rounded_rectangle([420, 700, 860, 740], radius=8, fill=(225, 245, 228), outline=(150, 200, 160))
        draw.text((440, 711), banner, fill=(30, 100, 50), font=font(14, bold=True))
    return image, spots


def mail_compose(to="", subject="", body="", saved=False):
    image, draw = base("Mailroom", "Mailroom: New Message", ["File", "Edit", "View", "Message", "Window", "Help"])
    spots = {"send": button(draw, 80, 96, "Send", fill=(225, 238, 255), text=(20, 70, 160))}
    button(draw, 146, 96, "Attach")
    button(draw, 222, 96, "Discard")
    for i, (label, value) in enumerate([("To:", to), ("Subject:", subject)]):
        y = 150 + i * 44
        draw.text((90, y + 10), label, fill=(110, 110, 110), font=font(14))
        draw.rectangle([180, y + 4, 1190, y + 34], outline=(205, 205, 212))
        draw.text((190, y + 10), value, fill=(20, 20, 20), font=font(14))
    draw.rectangle([80, 250, 1190, 690], outline=(205, 205, 212))
    draw.text((95, 265), body, fill=(20, 20, 20), font=font(14))
    if saved:
        draw.text((1080, 705), "Draft saved", fill=(120, 120, 120), font=font(12))
    return image, spots


def ledger(selected=False):
    image, draw = base("Ledger", "Ledger: Invoices 2026", ["File", "Edit", "View", "Records", "Window", "Help"])
    button(draw, 80, 96, "New Invoice")
    button(draw, 196, 96, "Export")
    draw.text((90, 148), "Number", fill=(110, 110, 110), font=font(13, bold=True))
    draw.text((260, 148), "Customer", fill=(110, 110, 110), font=font(13, bold=True))
    draw.text((640, 148), "Date", fill=(110, 110, 110), font=font(13, bold=True))
    draw.text((860, 148), "Amount (CHF)", fill=(110, 110, 110), font=font(13, bold=True))
    rows = [
        ("INV-2041", "Acme GmbH", "18 Dec 2026", "1'250.00"),
        ("INV-2040", "Birkenhof AG", "11 Dec 2026", "640.00"),
        ("INV-2039", "Coop Regio", "04 Dec 2026", "2'980.50"),
        ("INV-2038", "Acme GmbH", "27 Nov 2026", "1'250.00"),
    ]
    spots = {}
    for i, row in enumerate(rows):
        y = 176 + i * 40
        if i == 0:
            spots["newest"] = (80, y, 1200, y + 38)
            if selected:
                draw.rectangle([80, y, 1200, y + 38], fill=(210, 228, 255))
        draw.line([80, y + 38, 1200, y + 38], fill=(232, 232, 236))
        for x, value in zip([90, 260, 640, 860], row):
            draw.text((x, y + 10), value, fill=(20, 20, 20), font=font(14))
    return image, spots


def photos():
    image, draw = base("Photos", "Photos: Library", ["File", "Edit", "Image", "View", "Window", "Help"])
    colours = [(196, 160, 120), (120, 160, 196), (150, 190, 140), (200, 150, 170), (170, 170, 120), (130, 130, 170)]
    for i, colour in enumerate(colours):
        x, y = 100 + (i % 3) * 360, 130 + (i // 3) * 290
        draw.rectangle([x, y, x + 320, y + 250], fill=colour)
    return image, {}


def notes():
    image, draw = base("Notes", "Notes: Shopping", ["File", "Edit", "Format", "View", "Window", "Help"])
    for i, line in enumerate(["Shopping", "", "Milk", "Bread", "Coffee beans", "Batteries (AA)"]):
        draw.text((110, 120 + i * 30), line, fill=(20, 20, 20), font=font(18 if i == 0 else 15, bold=(i == 0)))
    return image, {}


INVOICE = "INV-2041   Acme GmbH   18 Dec 2026   1'250.00"
os.makedirs(folder, exist_ok=True)
entries = [{"screen": {"w": W, "h": H}}]
clock = 0.0
count = 0


def show(image, app, seconds=2):
    """The screen stays as `image` for some seconds: one frame each."""
    global clock, count
    for _ in range(seconds):
        name = f"{count:04d}.png"
        image.save(os.path.join(folder, name))
        entries.append({"t": clock, "frame": name, "app": app})
        clock += 1.0
        count += 1


def did(**what):
    """Something the person did, half a second before the next frame."""
    entries.append({"t": clock - 0.5, **what})


def click(box):
    x, y = centre(box)
    did(click={"x": x, "y": y, "button": "left"})


inbox, inbox_spots = mail_inbox()
show(inbox, "Mailroom", 3)
# Looking for the ledger: first the wrong windows.
click((300, 300, 340, 340))
show(photos()[0], "Photos", 2)
did(key="cmd+tab")
show(notes()[0], "Notes", 2)
did(scroll={"x": 600, "y": 400})
click((500, 400, 540, 440))
plain, ledger_spots = ledger()
show(plain, "Ledger", 2)
# The newest invoice: select its row and copy it.
click(ledger_spots["newest"])
did(key="cmd+c")
show(ledger(selected=True)[0], "Ledger", 2)
did(key="cmd+tab")
show(inbox, "Mailroom", 2)
click(inbox_spots["new"])
empty, compose_spots = mail_compose()
show(empty, "Mailroom", 2)
did(typed=20)
show(mail_compose(to="accounts@example.com")[0], "Mailroom", 2)
did(key="tab")
did(typed=14)
show(mail_compose(to="accounts@example.com", subject="Latest invoice")[0], "Mailroom", 2)
did(key="tab")
did(key="cmd+v")
filled = dict(to="accounts@example.com", subject="Latest invoice", body=INVOICE)
show(mail_compose(**filled)[0], "Mailroom", 2)
# The app saves the draft by itself: nobody did that.
show(mail_compose(saved=True, **filled)[0], "Mailroom", 2)
click(compose_spots["send"])
show(mail_inbox(banner="Message sent to accounts@example.com")[0], "Mailroom", 3)

if not frames_only:
    with open(os.path.join(folder, "recording.jsonl"), "w") as manifest:
        for entry in entries:
            manifest.write(json.dumps(entry) + "\n")
print(f"{count} frames in {folder}")
