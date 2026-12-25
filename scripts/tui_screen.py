"""What a TUI under test is showing, for scripts that wait for text on it.

Ratatui sends only the cells that changed and restyles text mid-phrase, so a
phrase on screen need not appear as such in the output. Wait for `Screen`
instead of searching the bytes.
"""

import codecs
import re
import unicodedata


class Screen:
    """Follow the cursor moves and text ratatui and ConPTY send."""

    csi = re.compile(r"\[([0-?]*)(?:[ -/]*)([@-~])")

    def __init__(self, rows, columns):
        self.rows, self.columns = rows, columns
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        self.pending = ""
        self.row, self.column = 1, 1
        self.clear()

    def clear(self):
        self.cells = [[" "] * self.columns for _ in range(self.rows)]

    def write(self, text):
        for char in text:
            if char == "\r":
                self.column = 1
            elif char == "\n":
                self.row += 1
            elif char == "\b":
                self.column = max(1, self.column - 1)
            elif char.isprintable() and not unicodedata.combining(char):
                if self.row <= self.rows and self.column <= self.columns:
                    self.cells[self.row - 1][self.column - 1] = char
                self.column += 2 if unicodedata.east_asian_width(char) in "WF" else 1

    def erase(self, start, end):
        if self.row <= self.rows:
            for column in range(max(start, 1), min(end, self.columns) + 1):
                self.cells[self.row - 1][column - 1] = " "

    def control(self, args, verb):
        if verb == "H":
            row, _, column = args.partition(";")
            self.row, self.column = int(row or 1), int(column or 1)
            return
        if args and not args.isdecimal():
            return
        count = int(args or 0)
        if verb == "J" and count == 2:
            self.clear()
        elif verb == "K":
            self.erase(self.column if count == 0 else 1,
                       self.column if count == 1 else self.columns)
        elif verb == "X":
            self.erase(self.column, self.column + max(count, 1) - 1)
        elif verb == "C":
            self.column += max(count, 1)

    def feed(self, data):
        """Accept bytes, or text a console library already decoded."""
        text = data if isinstance(data, str) else self.decoder.decode(data)
        plain, *escapes = (self.pending + text).split("\x1b")
        self.pending = ""
        self.write(plain)
        for i, fragment in enumerate(escapes):
            match = self.csi.match(fragment)
            if match is None:
                if i == len(escapes) - 1 and (not fragment or fragment.startswith("[")):
                    self.pending = "\x1b" + fragment
                continue
            self.control(*match.groups())
            self.write(fragment[match.end():])

    def lines(self):
        return ["".join(row) for row in self.cells]

    def contains(self, text):
        return any(text in line for line in self.lines())
