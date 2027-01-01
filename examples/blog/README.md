# Example blog folder

A folder as foer expects one. `make dev` copies it to `.dev/blog`, syncs the
copy to the dev server, publishes the posts under `blog/` and then keeps
watching, so work in `.dev/blog` and leave this one as it is.

| File | What it shows |
| --- | --- |
| `blog/hello-world.blog.md` | A post. Its address comes from its name: `/blog/hello-world` |
| `blog/a-post-with-a-picture/index.blog.md` | A post as a folder, with `signups.png` beside it |
| `drafts/not-yet.blog.md` | A post that is synced and not published |
| `notes/ideas.md` | A private note. It is not a post, so it is never uploaded |

This README is not a post either, and stays here.
