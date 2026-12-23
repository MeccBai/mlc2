# MLC landing page concept

Open [index.html](index.html) directly. The draft loads ../assets/logo_transparent.png and highlights MLC and shell snippets locally. No network connection or build step is required.

The logo stays in place as four cards rise into view. Each card links to a detail view with its own URL fragment. The layout switches from four columns to two on tablets and one on phones.

## Headlines

- Modern toolchains, instant builds, native performance
- An unprivileged `std`—what you see is what you get.
- Safe, but with more than one answer
- Multi-stage metaprogramming: ultimate expressiveness.

## Detail pages

- Performance — CLI build and example generator
- Library — verbatim MLC 0.5.3 source for format! and Lambda, with expandable usage examples
- Safety — rejected and accepted NLL examples, plus resource cleanup
- Metaprogramming — macro unit methods and a two-module const function

Each page opens with three technical notes. Follow the next topic link to read in sequence or return to the four cards. Each listing has a copy button. If the browser denies clipboard access, the page selects the text for manual copying.

Code and results are static excerpts. The page does not run a compiler. To try the two-module example, save the listings as `math.mml` and `main.mml` in the same directory and run `mlc run main.mml` there.

Review the logo scale, the transition into the cards, and headline readability.
