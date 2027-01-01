//! What `foer init` puts in a new folder.

pub const GITIGNORE: &str = ".foer/\n*.remote\n";

pub const SAMPLES: &[(&str, &str)] = &[(
    "blog/hello-world.blog.md",
    "---\ntitle: Hello, world\ndescription: The first post.\ntags: [news]\n---\n\nWrite here, in Markdown. Put images beside this file and point at them: `![alt](./picture.png)`.\n\n`foer publish blog/hello-world.blog.md` puts it live at `/blog/hello-world`.\n",
)];
