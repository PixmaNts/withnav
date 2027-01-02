---
name: python
description: Run a short Python computation with python3 through the bash tool, starting in your folder.
---

# Python

You hold `bash`, a general shell. Python runs through it: there is no separate Python tool.

- Run code with `python3`, in your folder (the shell starts there):

  ```bash
  python3 - <<'PY'
  print(sum(range(1, 11)))
  PY
  ```

  For longer code, write a `.py` file in your folder with your file tools when you hold them, then run `python3 file.py`.
- A command runs at once, unless it is recognised as dangerous (a deletion, a service restart…) or a rule of the owner stops it: it then waits for his approval. Say what the command does in one line before you run it.
- The shell is not a sandbox and not limited to Python or to your folder: it runs with the owner's account. Run only what the owner asked for. Do not install packages, delete files outside your folder or reach the network unless the owner asked for exactly that.
- Report the command's real output. If it failed, say so with its error; never invent a result.
