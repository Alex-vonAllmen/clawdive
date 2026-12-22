# A second model that finds positions

The model that works the screen does two things in every step: it decides what to do, and it says where on the picture to do it. Models differ a lot in the second. Some reason well and click beside the button; some small ones hit the button and cannot plan a task.

With a pointer, the two jobs go to two models. The screen model names what it wants, and the pointer says where that is:

```toml
[models.pointer]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = "qwen3.5:9b"
coordinates = "normalized_1000"
```

The screen model may then send `{"action": "click", "target": "the blue Send button at the bottom right"}` in place of `x` and `y`. `target` works for click, move and scroll; a drag takes `target` and `to_target`. A position the screen model gives itself is used as it is, and the pointer is not asked.

## What the pointer is sent

The screenshot the screen model was sent, with the same parts blacked out, and the description. Nothing else: not the task, not the conversation, not what was typed.

That is still a screenshot. So a pointer that runs elsewhere is not used while the screen model runs on this Mac: it would send off the Mac what the task keeps on it. You are told when that happens, and the screen model gives positions itself.

## What happens with its answer

The answer is a position, and it is treated as one. The action passes the same approval gate, the label check, the lists of apps and sites, and the check that the screen has not changed, as an action with a position from the screen model.

If the pointer says the thing is not on the screenshot, or answers with a place outside it, nothing is clicked. The screen model is told, and can describe the thing another way or give `x` and `y`. Three misses in a row end the task.

## `coordinates` matters

`coordinates` under `[models.pointer]` is the system the pointer answers in: `image_pixels` or `normalized_1000`. It is converted to the screen model's own system. With the wrong one a pointer misses everything, as the trial below shows for one model.

## What it costs

One call per thing pointed at, on top of the screen model's call. A step that clicks takes that much longer. What it buys is the choice of screen model: one that is fast or cheap or runs on the Mac, and aims badly on its own.

## Tried

`cargo run --example pointer_trial -- CONFIG` asks a model for four things on a drawn mail window, 1280 by 800, and for one thing that is not there. Through OpenRouter:

| Model | System | Found | The absent one | A call |
|---|---|---|---|---|
| Claude Haiku 5.5 | pixels | 4 of 4 | declined | 0.9 s |
| Qwen3 VL 30B | grid | 4 of 4 | declined | 2.4 s |
| Qwen 3.5 9B | grid | 4 of 4 | declined | 6.2 s |
| Qwen 3.5 9B | pixels | 0 of 4 | declined | 7.9 s |
| Qwen 3.7 Flash | grid | 3 of 4 | declined | 18.3 s |
| Gemma 3 4B | either | 0 of 4 | given a place | 1.0 s |

One task ran end to end on the stand-in desktop: Claude Haiku 5.5 named "Sign in button (blue, bottom right of the 'Add another account' form)", Qwen3 VL 30B answered on its grid in 1.1 s, and the click landed inside the button.

## Limits

- **Four targets on one drawn window is a small trial.** Real screens are denser, and nothing has run on a Mac.
- **The times are a hosted service's.** How fast a 9B model answers on a Mac is not measured.
- **A description can fit two things.** Asked for "the Send button" on a screen with two, the pointer picks one. The label check still asks before a click on a button that sends, pays or deletes.
- **Left to itself, a model that aims well gives positions.** Claude Haiku 5.5 named its target only when the task said to. The pointer is for screen models that do not aim well.
- **It is in the config file only**, not in the app's settings window.
