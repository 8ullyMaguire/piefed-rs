# Part 0: Welcome and Foundations

## Chapter 0.1: Welcome to FerrisFeed

### The Goal

By the end of this chapter, you will understand what FerrisFeed is, what you will build over this entire book, and how all the pieces fit together. You will also understand the learning method used in every chapter.

### Red Phase - The Failing Test

Stop for a moment. Before reading the next section, write down your answers to these questions on a piece of paper or in a text file.

1. What is a web application?
2. What do you think the three main software parts are that make a web application work?
3. What does the word "federated" mean when talking about a social media site?

Do not read ahead until you have tried to answer. It is okay if you are not sure. The important part is that you try first. This is the same pattern we will use for every chapter. You try first. Then you learn.

### Tips and Hints

Think about what happens when you visit a website. Your browser shows you pages. Where does the data on those pages come from? Where is that data stored when you close your browser?

### Your Turn

Write down your best guesses for the three questions above. When you are ready, keep reading.

### Green Phase - One Solution

FerrisFeed is a federated social media platform. Let me explain what that means piece by piece.

A social media platform lets people create accounts, write posts, comment on other people's posts, vote on content, send messages, and follow other users. Think of a forum where people discuss topics, or a site like Reddit or Mastodon.

A federated social media platform means there is not just one website. There are many websites called instances, and they can talk to each other. If you make an account on one instance, you can follow and message people on a different instance. Federation works like email. You can have a Gmail account and send email to someone with a Yahoo account. The two email servers talk to each other using a shared system. FerrisFeed uses a protocol called ActivityPub to do the same thing for social media posts.

In this book, you will build one instance of FerrisFeed. You will write every line of code yourself. By the end, you will have a working social media server that can do the following.

Let users register and log in. Create communities, which are groups for specific topics. Write posts and comment on posts. Vote on posts by upvoting or downvoting. React to posts with emoji reactions. Create polls for users to vote on. Search for posts, tags, and hashtags. Upload media files and videos. Send real-time chat messages over WebSockets. Follow other users. Talk to other Fediverse servers using ActivityPub.

That is a lot of features. Do not worry. We will build them one at a time, step by step. Each chapter adds one small piece.

Here is the big picture of how the software is put together.

A web application has three main parts. Think of them as three separate programs that work together.

The first part is the database. The database is a program that stores data on disk so it is not lost when the server turns off. FerrisFeed uses PostgreSQL. PostgreSQL stores user accounts, posts, comments, votes, and everything else in tables. When the server needs data, it asks PostgreSQL for it. When a user creates a post, the server tells PostgreSQL to save it.

The second part is the backend. The backend is a server program that runs all the time and waits for requests. When your browser wants to see a page, it sends an HTTP request to the backend. The backend decides what to do. It might need to get data from the database. It might need to check that you are logged in. Then it sends back a response. FerrisFeed's backend is written in Rust using a web framework called Axum. Rust is a programming language that is very fast and does not crash. Axum is a library that makes it easy to handle HTTP requests and send responses.

The third part is the frontend. The frontend is code that runs in your browser. It creates the buttons, text boxes, and pages that you see and click. FerrisFeed uses a Rust frontend framework called Leptos. Leptos lets you write the frontend in Rust too. This means you only need to learn one language for the whole project.

The three parts connect like this. You open your browser and type the address of your FerrisFeed server. Your browser sends an HTTP request to the backend. The backend receives the request, asks the database for the data it needs, and sends back a response. The frontend code in the browser takes that response and draws the page on your screen.

In the later parts of this book, you will also set up a secondary frontend called Photon. Photon is written with SvelteKit, which is a different frontend framework. This shows you that the backend can work with any frontend because they communicate over HTTP.

Each chapter in this book follows a pattern called Red-Green-Refactor. This comes from a programming practice called test-driven development. Here is how it works.

First is the Red phase. You are given a test that fails. A test is a piece of code that checks whether a specific part of your program works correctly. The test knows what the correct answer should be. When you run the test, it fails because you have not written the code yet. A failing test is often shown in red in your terminal. That is why this is called the Red phase.

Second is the Green phase. You write just enough code to make the test pass. You do not write extra code. You do not make it perfect. You just make the test turn green. The Green phase shows you one working solution and explains why each line of code does what it does.

Third is the Refactor phase. Now that the test passes, you can improve your code. You can make it cleaner, faster, or better organized. The test stays green the whole time because you are not changing what the code does, only how it looks.

This pattern ensures you always have working code. You never write a lot of code without knowing if it works. You build your project one small, working step at a time.

Here is a quick overview of all twelve parts of this book.

Part 0 is what you are reading now. It sets up everything you need. Rust, PostgreSQL, your project skeleton, and a hello world API.

Part 1 creates the database schema. You will design tables for users, communities, and posts. You will write database migrations with SQLx.

Part 2 adds authentication. Users can register with a password, log in, and get a session cookie. Passwords are hashed with argon2.

Part 3 adds communities. Users can create communities and list them.

Part 4 adds posts. Users can create posts in communities, list posts, and schedule posts for later.

Part 5 adds voting and comments. Users can upvote or downvote posts and write comments.

Part 6 adds search, tags, and hashtags. Users can search for content, add tags to posts, and see trending hashtags.

Part 7 adds reactions and polls. Users can react to posts with emojis and create polls with options for others to vote on.

Part 8 adds notifications and media uploads. Users get notified when someone replies or follows them. They can upload images and videos.

Part 9 adds real-time chat. Users can send messages to each other over WebSockets.

Part 10 adds user profiles, following, ActivityPub federation, and RSS feeds. Your FerrisFeed instance can talk to other servers on the Fediverse.

Part 11 sets up the Photon frontend using SvelteKit and connects it to your backend.

Part 12 wraps everything up with a full test suite, Docker container, and deployment to a server.

### Refactor and Try More

Write a short paragraph explaining FerrisFeed to a friend who does not know anything about programming. Use simple words. Include the three main parts. The goal is to make sure you can explain it in your own words.

### Watch Out

Do not skip this chapter even if you already know some of these terms. The Red-Green-Refactor pattern is important. Every chapter from now on assumes you know how it works. The architecture overview also gives you a map of the whole project. When we are deep in code in Part 4, you will be glad you have this map in your head.

---

## Chapter 0.2: Setting up Rust and Cargo

### The Goal

By the end of this chapter, you will have Rust and Cargo installed on your computer. You will create your first Rust project, compile it, and run it. You will understand what a Cargo.toml file contains and how Cargo manages your project.

### Red Phase - The Failing Test

Open your terminal and type this command:

```
rustc --version
```

If you do not have Rust installed, you will see an error message. The terminal will say something like "command not found: rustc" or "rustc is not recognized as an internal or external command."

This is our failing test. It fails because Rust is not installed yet. Our goal is to make this command work.

### Tips and Hints

Rust is installed using a tool called rustup. You can find the official install instructions at rustup.rs. The command is one line that downloads and runs the installer.

### Your Turn

Open your terminal. Type `rustc --version`. See the error. Then go to rustup.rs, follow the install instructions, and come back.

### Green Phase - One Solution

Go to rustup.rs in your web browser. You will see a command that looks like this:

```
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Copy that command. Paste it into your terminal and press Enter. The installer will ask you a question about which installation type you want. Type 1 and press Enter for the default installation.

The installer downloads Rust and Cargo. It places them in the `~/.cargo/bin` directory. It also adds this directory to your PATH by modifying your shell configuration file. The whole process takes a minute or two.

When the installer finishes, close your terminal and open a new one. Or run this command to reload your shell configuration:

```
source ~/.cargo/env
```

Now run the test again:

```
rustc --version
```

You will see output like this:

```
rustc 1.85.0 (4d91de4e4 2025-02-17)
```

The exact version number will be different if you are reading this book later. That is fine. Any recent stable Rust version works.

Now check that Cargo is also installed:

```
cargo --version
```

You will see something like:

```
cargo 1.85.0 (d73c2c44e 2025-02-06)
```

Both commands succeeded. Our test passes.

Before we move on, let me explain a few more Cargo commands you will use often.

`cargo build` compiles your project but does not run it. The compiled binary goes in the `target/debug/` directory. Use `cargo build` when you want to check that your code compiles without errors.

`cargo check` compiles your project but skips the final step of producing a binary. It only checks for errors. This is much faster than `cargo build` because it stops early. Use `cargo check` when you are writing code and just want to see if it compiles.

`cargo run` compiles your project and then runs the binary in one step.

`cargo test` compiles your project in test mode and runs all the test functions.

`cargo clean` deletes the entire `target/` directory. Use this when you want a completely fresh build. Cargo will re-download and recompile everything next time you build.

Now let us create your first Rust project. Run this command:

```
cargo new hello-ferrisfeed
```

Cargo creates a new directory called `hello-ferrisfeed` with this structure:

```
hello-ferrisfeed/
  Cargo.toml
  src/
    main.rs
```

Let us look at the files. First, open `hello-ferrisfeed/Cargo.toml` in your editor. It will look like this:

```toml
[package]
name = "hello-ferrisfeed"
version = "0.1.0"
edition = "2021"
description = "A hello world project for FerrisFeed"

[dependencies]
```

Every Rust project has a Cargo.toml file. This file is called the manifest. It tells Cargo everything about your project.

The `[package]` section has metadata about your project. The `name` field is the name of your project. Cargo uses this name when compiling. The `version` field follows semantic versioning, which means major.minor.patch. The `edition` field tells Rust which language edition to use. Edition 2021 is the current edition at the time of writing.

The `[dependencies]` section lists the external libraries your project uses. Right now it is empty because our hello world program does not need any external code.

Now open `hello-ferrisfeed/src/main.rs`. It will look like this:

```rust
fn main() {
    println!("Hello, world!");
}
```

This is a simple Rust program. Every Rust program starts at the `main` function. The `println!` macro prints text to the terminal.

Let us build and run this program.

```
cd hello-ferrisfeed
cargo run
```

You will see Cargo compile the program and then run it. The output will be:

```
   Compiling hello-ferrisfeed v0.1.0 (/home/user/hello-ferrisfeed)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.25s
     Running `target/debug/hello-ferrisfeed`
Hello, world!
```

Cargo does several things when you run `cargo run`. First, it checks if any files have changed since the last build. If they have, it recompiles. Then it runs the resulting binary. The compiled binary goes in the `target/debug/` directory.

You can also use `cargo build` to compile without running:

```
cargo build
```

Your compiled program is at `target/debug/hello-ferrisfeed`. You can run it directly:

```
./target/debug/hello-ferrisfeed
```

The output is the same. `cargo run` just combines build and run in one step.

There are two build profiles in Cargo. The `dev` profile is the default. It compiles fast but the resulting program runs slower. It also includes debug information so you can use a debugger. Use `cargo build --release` for the release profile. The release profile takes longer to compile but the resulting program runs much faster.

```
cargo build --release
```

The release binary is at `target/release/hello-ferrisfeed`.

Let me explain more about the Cargo.toml file structure, since you will be editing it often.

The `[package]` section contains metadata. The `name` field must be a valid Rust identifier or hyphenated name. Cargo uses it as the binary name and when other projects reference your crate. The `version` field follows semantic versioning: MAJOR.MINOR.PATCH. You increment MAJOR when you make breaking changes. You increment MINOR when you add features. You increment PATCH when you fix bugs. For now, version 0.1.0 means we are still developing the initial version.

The `edition` field tells Rust which language version to use. Edition 2021 is current at the time of writing. Each edition can have small changes to the language. Using the latest edition gives you access to the newest Rust features.

The `[dependencies]` section lists every external crate your project needs. Each line has a crate name and a version requirement. For example, `serde = "1"` means "any version of serde that is compatible with version 1.x.x." Cargo uses semantic versioning to find the latest compatible version.

There are also two less common sections you should know about.

`[dev-dependencies]` lists crates that are only needed for tests, examples, or benchmarks. These crates are not compiled into your release build. For example, you might add a testing library as a dev-dependency.

`[features]` defines optional features that enable or disable parts of your crate. Features can turn on optional dependencies. We will use features in later chapters.

Now you know enough about Cargo.toml to work with any Rust project in this book.

### Refactor and Try More

Change the `println!` statement in main.rs to print a different message. For example, print "FerrisFeed starts here!" Run the program again with `cargo run`. Cargo will detect the change and recompile automatically.

### Watch Out

If you get a "command not found" error after installing Rust, your PATH may not include `~/.cargo/bin`. Run `source ~/.cargo/env` to add it for the current terminal session. To make the change permanent, restart your terminal or add the path to your shell configuration file.

Do not use the system package manager to install Rust if you can avoid it. Your distribution may not have the latest version. Always use rustup. Rustup lets you switch between Rust versions easily and keeps you on the latest stable release.

---

## Chapter 0.3: Setting up PostgreSQL and Node.js

### The Goal

By the end of this chapter, you will have PostgreSQL installed and running on your computer. You will create a database that FerrisFeed will use. You will also install Node.js, which we will need for the frontend build tools in later parts.

### Red Phase - The Failing Test

Open your terminal and type these two commands:

```
psql --version
node --version
```

If you do not have PostgreSQL installed, `psql` will give you a "command not found" error. If you do not have Node.js installed, `node` will give you the same error.

These are our failing tests. They fail because PostgreSQL and Node.js are not installed yet. Our goal is to make both commands work.

### Tips and Hints

PostgreSQL is a database server. You need to install it AND start the server process before it works. Node.js is a JavaScript runtime. You can install it directly or use a version manager like nvm.

### Your Turn

Run `psql --version` and `node --version` to confirm they fail. Then follow the instructions below to install both.

### Green Phase - One Solution

Let us install PostgreSQL first.

The installation command depends on your operating system.

On Arch Linux or Manjaro:

```
sudo pacman -S postgresql
```

On Ubuntu or Debian:

```
sudo apt update
sudo apt install postgresql postgresql-contrib
```

On Fedora:

```
sudo dnf install postgresql-server postgresql-contrib
```

On macOS with Homebrew:

```
brew install postgresql@16
```

After the package manager finishes, PostgreSQL is installed but the server is not running yet. You need to start it.

On Arch Linux and Manjaro, you also need to initialize the database cluster before starting the server for the first time:

```
sudo -u postgres initdb --locale en_US.UTF-8 -D /var/lib/postgres/data
```

Then start the PostgreSQL service:

```
sudo systemctl start postgresql
```

To make PostgreSQL start automatically when you boot your computer:

```
sudo systemctl enable postgresql
```

On Ubuntu and Debian, the database cluster is initialized automatically during installation. Just start the service:

```
sudo systemctl start postgresql
sudo systemctl enable postgresql
```

On macOS with Homebrew:

```
brew services start postgresql@16
```

Now test that PostgreSQL is running:

```
psql --version
```

You should see output like:

```
psql (PostgreSQL) 16.4
```

The exact version number may be different. What matters is that the command succeeds.

Now create a database for FerrisFeed. PostgreSQL has a default user called `postgres`. You can run commands as that user with `sudo -u postgres`. Or you can create a new user. Let us create a database that our FerrisFeed server can use.

First, create a database called `ferrisfeed`:

```
sudo -u postgres createdb ferrisfeed
```

Verify the database exists by connecting to it:

```
psql -d ferrisfeed
```

You should see the PostgreSQL interactive terminal with a prompt that looks like this:

```
psql (16.4)
Type "help" for help.

ferrisfeed=#
```

Type `\q` and press Enter to exit the PostgreSQL shell.

Your database is ready. Later, when we write the backend code, we will connect to this database using a connection string. The connection string looks like this:

```
postgres://localhost/ferrisfeed
```

By default, PostgreSQL trusts local connections. This means you can connect without a password when you are logged in as the same user on the same machine. If you set up PostgreSQL differently, your connection string may need a username and password, like this:

```
postgres://username:password@localhost/ferrisfeed
```

We will use the simpler format in this book because it keeps things easy during development.

Now let us install Node.js.

On Arch Linux or Manjaro:

```
sudo pacman -S nodejs npm
```

On Ubuntu or Debian:

```
sudo apt install nodejs npm
```

On Fedora:

```
sudo dnf install nodejs npm
```

On macOS with Homebrew:

```
brew install node
```

After installation, test it:

```
node --version
npm --version
```

You should see version numbers for both:

```
v22.11.0
11.0.0
```

Node.js is now installed. We will not use it right away, but it needs to be ready for when we work on the frontend build setup in Part 11.

### Refactor and Try More

Create a second database called `ferrisfeed_test`. We will use it later for running tests without affecting the main database. Use the same `createdb` command from above but with a different name.

### Watch Out

If `psql --version` succeeds but you cannot connect to the database, the PostgreSQL server may not be running. Check with `sudo systemctl status postgresql` on Linux or `brew services list` on macOS. If the server is not running, start it.

If you get a "role does not exist" error when running `psql -d ferrisfeed`, it means your system user does not have a PostgreSQL user account. Run `sudo -u postgres createuser --superuser $(whoami)` to create one, then try again.

---

## Chapter 0.4: Creating the project skeleton

### The Goal

By the end of this chapter, you will have a Cargo workspace with three members. The workspace directory structure will match what the rest of the book expects. You will create the Cargo.toml files, the source directories, and placeholder main.rs files. The workspace will compile successfully.

### Red Phase - The Failing Test

Create the main project directory and the workspace Cargo.toml file. Then run `cargo build` and watch it fail.

First, create the top-level FerrisFeed directory:

```
cd /path/to/rust-projects
mkdir FerrisFeed
cd FerrisFeed
```

Create a file called `Cargo.toml` at the root of the FerrisFeed directory with this content:

```toml
[workspace]
members = ["backend", "frontend", "tests"]
resolver = "2"
```

Now run:

```
cargo build
```

You will see an error like this:

```
error: current package believes it's in a workspace when it's not:
current: /home/user/code/rust/FerrisFeed/Cargo.toml
workspace: /home/user/code/rust/FerrisFeed/Cargo.tomk

note: this error originates in the workspace configuration.
```

The error message may be slightly different. The main point is that the build fails because the workspace members do not exist yet as Rust packages. Cargo expects each member listed in `members` to have a valid `Cargo.toml` file and a `src/main.rs` file. We have not created those yet.

### Tips and Hints

Each workspace member is a directory with its own Cargo.toml file. The member name in the workspace Cargo.toml is the directory name relative to the workspace root. Each member directory needs a `src/` directory with at least a `main.rs` file inside.

### Your Turn

Create the directory structure for all three workspace members. Then create Cargo.toml and src/main.rs for each one. Run `cargo build` at the workspace root. When it compiles without errors, you are done.

### Green Phase - One Solution

Let us create the three member directories and their src subdirectories.

```
mkdir -p backend/src
mkdir -p frontend/src
mkdir -p tests/src
```

Now create the Cargo.toml file for each member. Start with `backend/Cargo.toml`:

```toml
[package]
name = "ferrisfeed-backend"
version = "0.1.0"
edition = "2021"
description = "FerrisFeed backend in Rust + Axum"

[dependencies]
axum = { version = "0.8", features = ["multipart", "ws"] }
tokio = { version = "1", features = ["full"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tower-http = { version = "0.6", features = ["cors", "fs"] }
tracing = "0.1"
tracing-subscriber = "0.3"
sqlx = { version = "0.8", features = ["runtime-tokio", "postgres", "migrate", "chrono"] }
chrono = { version = "0.4", features = ["serde"] }
uuid = { version = "1", features = ["v4", "serde"] }
dotenvy = "0.15"
```

Now `frontend/Cargo.toml`:

```toml
[package]
name = "ferrisfeed-frontend"
version = "0.1.0"
edition = "2021"
description = "FerrisFeed frontend in Leptos"

[dependencies]
leptos = { version = "0.8", features = [] }
leptos_meta = "0.8"
leptos_router = "0.8"
console_error_panic_hook = "0.1"
wasm-bindgen = "0.2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[features]
hydrate = ["leptos/hydrate"]
```

Now `tests/Cargo.toml`:

```toml
[package]
name = "ferrisfeed-tests"
version = "0.1.0"
edition = "2021"
description = "Integration tests for FerrisFeed"

[dependencies]
reqwest = { version = "0.12", features = ["json"] }
serde_json = "1"
tokio = { version = "1", features = ["full"] }
```

Now create simple placeholder src/main.rs files for each member.

`backend/src/main.rs`:

```rust
fn main() {
    println!("FerrisFeed backend starting...");
}
```

`frontend/src/main.rs`:

```rust
fn main() {
    println!("FerrisFeed frontend starting...");
}
```

`tests/src/main.rs`:

```rust
fn main() {
    println!("FerrisFeed tests running...");
}
```

Now run cargo build from the workspace root:

```
cd /path/to/FerrisFeed
cargo build
```

Cargo will download all the dependencies for all three workspace members and compile everything. The first build takes a few minutes because Cargo downloads and compiles all the crates. Subsequent builds are much faster.

When the build finishes, you will see output like this:

```
   Compiling ferrisfeed-backend v0.1.0 (/home/user/code/rust/FerrisFeed/backend)
   Compiling ferrisfeed-frontend v0.1.0 (/home/user/code/rust/FerrisFeed/frontend)
   Compiling ferrisfeed-tests v0.1.0 (/home/user/code/rust/FerrisFeed/tests)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 45.72s
```

All three members compiled. The workspace is set up.

Let me explain what each workspace member does.

The `backend` member is where all the server code lives. This is the Rust + Axum HTTP server that handles API requests, talks to PostgreSQL, and serves data to the frontend. In the next chapter, we will start writing real code here.

The `frontend` member is the Leptos frontend. Leptos is a Rust frontend framework that compiles to WebAssembly. WebAssembly is a binary format that runs in the browser. The frontend code handles everything the user sees and clicks.

The `tests` member contains integration tests. These tests start the backend server and send HTTP requests to it to make sure everything works correctly. Integration tests test the whole system together, not just individual functions.

The workspace Cargo.toml at the root has the `[workspace]` section that lists all three members. The `resolver = "2"` line tells Cargo to use the version 2 dependency resolver. This resolver handles dependency conflicts better than the older version 1. It is the default for projects using the 2021 edition, but it is good practice to be explicit about it.

Let me explain how a Cargo workspace works. When you run `cargo build` at the workspace root, Cargo builds all workspace members. Each member gets compiled separately, but shared dependencies are only compiled once. The compiled output goes into a single `target/` directory at the workspace root. This saves disk space and build time because common dependencies like `tokio` and `serde` are only compiled once for all members.

You can also build a single member using the `-p` flag. For example, `cargo build -p ferrisfeed-backend` builds only the backend. The `-p` flag is short for `--package`. We will use this flag often because building all three members takes longer than building just one.

Each workspace member must have a unique package name. The package names in our Cargo.toml files are `ferrisfeed-backend`, `ferrisfeed-frontend`, and `ferrisfeed-tests`. These names are how you refer to each member with the `-p` flag.

Workspaces are useful for projects with multiple related crates. They let you organize code into separate packages while sharing a single build. FerrisFeed uses a workspace because the backend, frontend, and tests are separate packages that depend on different crates. The backend needs Axum and SQLx. The frontend needs Leptos. The tests need reqwest. Each package only depends on what it needs.

Notice that the backend Cargo.toml includes `dotenvy` as a dependency. The `dotenvy` crate loads environment variables from a `.env` file. This is useful during development because you can keep configuration like the database URL in a file instead of typing it every time. In production, you would set these variables through your deployment system instead. We will create a `.env` file in Part 1.

### Refactor and Try More

Add a fourth workspace member called `common` for shared code between the backend and frontend. Create the directory, Cargo.toml, and src/lib.rs. Add it to the workspace members list. We will not use it in this book, but it is a common workspace pattern.

### Watch Out

The member names in the workspace Cargo.toml are directory paths, not package names. If your member directory is called `backend`, you write `"backend"` in the members list. The package name inside that directory's Cargo.toml can be anything, like `ferrisfeed-backend`.

If cargo build fails with a "could not find `Cargo.toml`" error, double-check that the directory structure matches the members list. Each listed member needs an actual directory with a Cargo.toml file inside it.

---

## Chapter 0.5: Hello world with Axum

### The Goal

By the end of this chapter, you will have a working Axum HTTP server. It will have two endpoints. The health endpoint returns JSON with the server status. The root endpoint returns a plain text welcome message. You will be able to start the server and test both endpoints with curl.

### Red Phase - The Failing Test

We will write a Rust unit test first. This test calls the health function and checks that it returns the correct data.

In the file `backend/src/main.rs`, replace the placeholder code with this test. Put it at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_response() {
        let resp = health().await;
        let value = resp.0;
        assert_eq!(value["status"], "ok");
        assert_eq!(value["version"], "0.1.0");
        assert_eq!(value["name"], "FerrisFeed");
    }
}
```

Now run the test:

```
cd /path/to/FerrisFeed
cargo test -p ferrisfeed-backend
```

The test will fail. The error message will say something like "cannot find function `health` in this scope." That is because we have not written the health function yet. This is our failing test. It tells us exactly what we need to build.

### Tips and Hints

A function called `health()` needs to exist. It needs to be an async function. It should return a `Json<Value>` from axum. The json value must have fields `status`, `version`, and `name` with the correct string values.

### Your Turn

Open `backend/src/main.rs` in your editor. Write the Axum server code that makes the test pass. Use the test as your guide. When `cargo test -p ferrisfeed-backend` passes, you are done.

### Green Phase - One Solution

Here is the complete `backend/src/main.rs` that makes the test pass:

```rust
use axum::{routing::get, Router, Json};
use std::net::SocketAddr;
use serde_json::{json, Value};
use tracing_subscriber;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let app = Router::new()
        .route("/", get(hello))
        .route("/api/health", get(health));

    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    tracing::info!("Server running on {}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn hello() -> &'static str {
    "Hello from FerrisFeed!"
}

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": "0.1.0",
        "name": "FerrisFeed"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_response() {
        let resp = health().await;
        let value = resp.0;
        assert_eq!(value["status"], "ok");
        assert_eq!(value["version"], "0.1.0");
        assert_eq!(value["name"], "FerrisFeed");
    }
}
```

Let me explain each line.

The first four lines are `use` statements. They bring in the parts of the Axum library that we need. `Router` is the main object that holds all our routes. `routing::get` is a function that tells Axum to handle GET requests. `Json` is a wrapper that tells Axum to send JSON responses. `SocketAddr` holds an IP address and port number. `json!` is a macro that creates JSON values easily. `Value` is a type that can hold any JSON value. `tracing_subscriber` sets up logging.

The `#[tokio::main]` line is a macro. It turns the `main` function into an async function that runs on the Tokio runtime. Tokio is the async runtime that Rust uses for network operations. The `async` keyword means the function can pause and wait for things like network requests without blocking the whole program. If you did not use async code, your server would only handle one request at a time. Every other user would have to wait. Async code lets the server handle thousands of connections at the same time.

Inside `main`, the first line initializes the tracing subscriber. Tracing is a logging system. It prints messages about what the server is doing. This line sets it up with default settings that print to the terminal. Without this line, you would not see any log messages when the server starts or when requests come in. The `tracing_subscriber::fmt::init()` call configures the logger to print formatted log lines to standard output. Later, when we add database queries and error handling, these log messages will help us debug problems.

Next, we create a `Router` using `Router::new()`. The Router is the central object in Axum. It maps URL paths to handler functions. Every HTTP request that arrives goes through the Router. The Router decides which function should handle it based on the URL path and the HTTP method.

We add two routes. The `.route("/", get(hello))` line says: when someone sends a GET request to the path `/`, call the `hello` function. The first argument is the path string. The second argument is the handler. `get(hello)` means this route only matches GET requests. If someone sends a POST request to `/`, Axum returns a 405 Method Not Allowed error.

The `.route("/api/health", get(health))` line says: when someone sends a GET request to `/api/health`, call the `health` function. The path `/api/health` is nested under `/api` to keep our API endpoints organized. In later chapters, we will add more routes like `/api/posts`, `/api/communities`, and `/api/auth/register`.

The `let addr = SocketAddr::from(([0, 0, 0, 0], 8080));` line creates a socket address. The four zeros mean "listen on all network interfaces." Port 8080 is the port the server will listen on. We use port 8080 because ports below 1024 require special permissions, and 8080 is a common port for development servers.

The `tracing::info!` line logs a message when the server starts.

The next line creates a TCP listener. `tokio::net::TcpListener::bind(addr).await.unwrap();` tells the operating system to start accepting connections on port 8080. The `.await` keyword pauses the function until the listener is ready. The `.unwrap()` crashes the program if binding fails, for example if port 8080 is already in use.

The last line in main starts the Axum server. `axum::serve(listener, app).await.unwrap();` takes the listener and the router and starts handling requests. This line runs forever until you stop the program with Ctrl+C. The `axum::serve` function is the bridge between the Tokio TCP listener and the Axum Router. Each incoming connection is processed by the Router, which matches the request URL to a handler function.

In the real FerrisFeed codebase, the server also loads a `.env` file using `dotenvy::dotenv().ok()`. This line looks for a file called `.env` in the current directory and loads the environment variables from it. The `DATABASE_URL` environment variable is read from this file or from the system environment. We will add this line in Part 1 when we need to connect to PostgreSQL. For now, our server does not need environment variables.

Now let us talk about the two handler functions.

The `hello` function is simple. It is an async function that returns `&'static str`. This means it returns a string that lives for the entire duration of the program. The function just returns the text "Hello from FerrisFeed!" Axum automatically converts this into an HTTP response with status 200 and content type text/plain. Axum knows how to convert common Rust types into HTTP responses because it implements a trait called `IntoResponse` for each type. The `&'static str` type has an `IntoResponse` implementation that creates a plain text response.

The `health` function returns `Json<Value>`. This tells Axum to send the response as JSON. JSON stands for JavaScript Object Notation. It is a text format that computers use to exchange data. A JSON object looks like this: `{"key": "value"}`. JSON has strings, numbers, booleans, arrays, and nested objects. Almost every web API uses JSON to send and receive data.

Inside the function, we create a JSON object using the `json!` macro. The macro takes Rust-like syntax and produces a `serde_json::Value`. The object we create has three fields. `status` is the string "ok". `version` is the string "0.1.0". `name` is the string "FerrisFeed".

The `Json()` wrapper around the json! macro tells Axum to serialize it and send it with the correct Content-Type header. The header tells the browser or API client that the response is JSON. Without this wrapper, Axum would not know how to send the data. The `Json` struct implements `IntoResponse` for any type that implements `Serialize`. The `serde_json::Value` type implements `Serialize`, so it works automatically.

Let me explain why we return JSON from the health endpoint instead of plain text. The frontend and other API clients need to read the server status programmatically. With JSON, they can parse the response and read the `status` field. If we returned plain text, they would have to guess what the text means. JSON is structured. The structure makes it predictable.

Now let us look at the layers we apply to the server. We currently have no middleware layers. In a real application, you would add CORS, session management, and logging layers. We will add those in later chapters. The `tower-http` crate provides middleware like CORS. The `tower-sessions` crate provides session management. For now, our server is clean and simple.

The server uses Tokio's async runtime. When a request comes in, Tokio creates a small task to handle it. While that task waits for data from the database, Tokio switches to another task. This lets a single server thread handle thousands of connections at the same time. This is why Rust is a good choice for web servers. It gives you the speed of C with the safety of modern type systems.

Now let us talk about the test at the bottom.

The `#[cfg(test)]` line is a conditional compilation attribute. It means the code below only gets compiled when you run `cargo test`. When you build the program for production, the test code is excluded. This keeps the final binary small and prevents test code from running in production.

The `mod tests` block creates a module called `tests`. Modules are Rust's way of organizing code into groups. Putting tests inside a module keeps them separate from the main code. The `#[cfg(test)]` attribute on the module means the entire module is only compiled during testing.

Inside the test module, `use super::*;` brings in everything from the parent module. This gives the test access to the `health` function. The asterisk is a glob import. It imports all public items from the parent module. In Rust, child modules can access private items from their parent module. This means our tests can call private functions like `health()` and `hello()` even though they are not marked `pub`.

The `#[tokio::test]` attribute makes the test function async. Without it, we could not call `health().await` because `health` is an async function. The `tokio::test` attribute creates a Tokio runtime and runs the test on it. Each test gets its own runtime. This means tests are isolated from each other.

Inside the test, `let resp = health().await;` calls the health function directly. No HTTP server needs to be running. We are testing the function itself, not the HTTP layer. This is called a unit test. A unit test tests one small piece of code in isolation. Later, we will write integration tests that start the full server and send real HTTP requests.

The `health` function returns `Json<Value>`. The `Json` struct has a `.0` field that contains the inner `Value`. We access it with `let value = resp.0;`.

Then we use three `assert_eq!` calls to check each field. If any field does not match, the test fails with a message showing what the actual value was.

The `assert_eq!` macro is one of several assertion macros in Rust. Here are the ones you will use most often:

`assert_eq!(a, b)` checks that `a` and `b` are equal. If they are not, the test fails and prints both values.

`assert_ne!(a, b)` checks that `a` and `b` are not equal.

`assert!(condition)` checks that the condition is true. Use this when you are checking a boolean expression.

All three macros take an optional custom message: `assert_eq!(a, b, "message: {}", details)`. Use custom messages when the default error message is not clear enough.

Now run the test to confirm it passes:

```
cargo test -p ferrisfeed-backend
```

You should see:

```
running 1 test
test tests::test_health_response ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The test passes. Now let us verify the full server works by running it and sending requests with curl.

Start the server in the background:

```
cargo run -p ferrisfeed-backend &
```

Wait a second for the server to start, then send a request:

```
curl http://localhost:8080/
```

You should see:

```
Hello from FerrisFeed!
```

Now test the health endpoint:

```
curl http://localhost:8080/api/health
```

You should see:

```
{"status":"ok","version":"0.1.0","name":"FerrisFeed"}
```

Stop the server:

```
kill %1
```

The server works. You have a working Axum HTTP server with two endpoints.

### Refactor and Try More

Add a third endpoint at `/api/version` that returns just the version as a JSON string. Write a test for it before you write the handler. Follow the Red-Green pattern.

### Watch Out

If you get a "port 8080 already in use" error, you may already have a process running on that port. Use `lsof -i :8080` to find the process ID and `kill <pid>` to stop it.

If the test shows "no test in binary", make sure the test function is inside a `#[cfg(test)] mod tests` block at the bottom of main.rs.

---

## Chapter 0.6: Adding the frontend skeleton

### The Goal

By the end of this chapter, you will have a minimal Leptos frontend that compiles. It will not do anything yet. It will just show a simple "Hello from FerrisFeed!" message in the browser. We are setting up the skeleton so the code compiles and the structure is ready for later parts.

### Red Phase - The Failing Test

We will write a shell-level test. Run cargo check on the frontend workspace member before we have written any frontend code.

```
cd /path/to/FerrisFeed
cargo check -p ferrisfeed-frontend
```

This will compile the frontend code. But right now, frontend/src/main.rs only has a placeholder that prints to the terminal. Our goal is to replace it with a real Leptos application that compiles to WebAssembly.

Actually, let us write a proper failing test. Our test will be a Rust test inside the frontend code that checks the app renders a greeting.

Create a file `frontend/src/app.rs` with this content first (before writing app.rs for real):

```rust
// This file will contain the Leptos App component
// For now, it is empty, which will cause a compile error
```

Then update `frontend/src/main.rs` to reference it:

```rust
mod app;

use app::*;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
```

Now run cargo check:

```
cargo check -p ferrisfeed-frontend
```

The build will fail because the `App` component does not exist in `frontend/src/app.rs`. The error message will say something like "cannot find value `App` in module `app`." This is our failing test. We need to write the App component to make it compile.

### Tips and Hints

A Leptos App component is a function annotated with `#[component]`. It returns an `impl IntoView`. You can use `view! { }` to write HTML-like code inside Rust. The view macro creates HTML elements that Leptos can render in the browser.

### Your Turn

Open `frontend/src/app.rs` and write a minimal Leptos component. The component should render a `<div>` with the text "Hello from FerrisFeed!" Run `cargo check -p ferrisfeed-frontend` after each change until it compiles without errors.

### Green Phase - One Solution

Here is the complete `frontend/src/app.rs`:

```rust
use leptos::*;

#[component]
pub fn App() -> impl IntoView {
    view! {
        <div>
            <h1>"Hello from FerrisFeed!"</h1>
        </div>
    }
}
```

And `frontend/src/main.rs`:

```rust
mod app;

use app::*;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}
```

Let me explain how this works.

The `app.rs` file starts with `use leptos::*;`. This imports everything from the leptos crate. The star imports all the public types, macros, and functions we need.

The `#[component]` attribute tells Leptos that this function is a Leptos component. A component is a reusable piece of UI. Components can take parameters, but this one does not. It is the simplest possible component.

The function returns `impl IntoView`. The `IntoView` trait is Leptos's way of saying "something that can be rendered." The function body does not return a value directly. Instead, it evaluates the `view!` macro, which produces the return value.

The `view!` macro looks like HTML but it is actually Rust code. It creates virtual DOM elements that Leptos can render in the browser. The `<div>` creates a div element. Inside the div, the `<h1>` creates a heading. The text "Hello from FerrisFeed!" goes inside the heading.

Notice the quotation marks around the text. In the view macro, text strings must be in double quotes. This distinguishes them from Rust expressions. If you write `<h1>Hello</h1>` without quotes, Leptos tries to interpret `Hello` as a Rust variable name.

The `main.rs` file has two parts. First, `mod app;` tells Rust to load the `app` module from `app.rs`. The `use app::*;` imports everything from that module so we can use `App` directly.

Inside `main`, `console_error_panic_hook::set_once();` sets up better error messages for WebAssembly. Without this line, when the Rust code panics in the browser, the error message is not helpful. This line makes it show a useful message.

The last line `leptos::mount::mount_to_body(App);` tells Leptos to create the App component and insert it into the HTML body. This is where the frontend comes to life. Leptos compiles the component into efficient WebAssembly code that runs in the browser.

Now compile the frontend to make sure everything works:

```
cargo check -p ferrisfeed-frontend
```

You should see:

```
    Checking ferrisfeed-frontend v0.1.0 (/home/user/code/rust/FerrisFeed/frontend)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.31s
```

The frontend compiles. We cannot actually run it in a browser yet because we need a build step that compiles to WebAssembly. That will come in Part 11 when we set up the full frontend build pipeline.

For now, we have a valid, compiling Leptos frontend skeleton. The structure is in place. When we get to the frontend chapters, we will expand this skeleton into real pages.

### Refactor and Try More

Add a `<p>` element after the `<h1>` with a short description of what FerrisFeed is. For example: "A federated social media platform built with Rust." Re-run cargo check to confirm it still compiles.

### Watch Out

If you get an error about `#[component]` not found, make sure you have `use leptos::*;` at the top of app.rs. The component macro comes from Leptos and is not available without the import.

If cargo check takes a long time, that is normal for the first build. Leptos has many dependencies. Subsequent builds will be much faster.

Do not worry about running the frontend in a browser right now. The frontend code compiles to WebAssembly, which requires a special build setup. We will set that up in a later part.

---

## Chapter 0.7: First test - verifying the health endpoint

### The Goal

By the end of this chapter, you will have a working unit test for the health endpoint. You will understand how to write async tests in Rust, how to run them with cargo test, and how to add tests as you build new features. This is the foundation for the test-driven development we will use throughout the book.

### Red Phase - The Failing Test

We already wrote a basic test in Chapter 0.5. Let us expand it. Add this test to the `#[cfg(test)]` block at the bottom of `backend/src/main.rs`:

```rust
#[tokio::test]
async fn test_health_response_has_required_fields() {
    let resp = health().await;
    let value = resp.0;

    assert!(value.get("status").is_some(), "Response must have a 'status' field");
    assert!(value.get("version").is_some(), "Response must have a 'version' field");
    assert!(value.get("name").is_some(), "Response must have a 'name' field");

    assert_eq!(value["status"], "ok", "Status should be 'ok'");
    assert!(value["version"].as_str().unwrap().len() > 0, "Version string should not be empty");
}
```

Run the tests:

```
cargo test -p ferrisfeed-backend
```

Both tests should pass because we already wrote the health function. That is fine. The purpose of this chapter is not to see a test fail. It is to understand how tests work in depth and to build good testing habits.

Now let us write a test that really fails. Add a third test that checks the root endpoint returns "Hello from FerrisFeed!":

```rust
#[tokio::test]
async fn test_hello_response() {
    let result = hello().await;
    assert_eq!(result, "Hello from FerrisFeed!");
}
```

This test calls the `hello` async function directly and checks that it returns the correct string. Since we already wrote the hello function in Chapter 0.5, this test passes too.

Now let us write a test that fails because the function does not exist yet. Add this to the test module:

```rust
#[tokio::test]
async fn test_server_responds_on_root() {
    let body = get_root_body().await;
    assert_eq!(body, "Hello from FerrisFeed!");
}
```

This test calls a function called `get_root_body` that we have not written yet. Run the test:

```
cargo test -p ferrisfeed-backend
```

You will see:

```
error[E0425]: cannot find function `get_root_body` in this scope
  --> backend/src/main.rs:37:23
   |
37 |     let body = get_root_body().await;
   |                ^^^^^^^^^^^^^ not found in this scope
```

This is our failing test. The function does not exist. We will write it to make the test pass.

### Tips and Hints

The `get_root_body` function can use `axum::test::TestServer` or you can simply call the `hello` function directly. The test is checking the response body of the root endpoint. Since `hello` is the handler for the root endpoint, calling `hello().await` is equivalent to requesting the root path.

### Your Turn

Write the `get_root_body` function in `backend/src/main.rs`. It should call the hello function and return the string. Run `cargo test -p ferrisfeed-backend` until all three tests pass.

### Green Phase - One Solution

Here is the updated test module with all three tests and the helper function:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_response() {
        let resp = health().await;
        let value = resp.0;
        assert_eq!(value["status"], "ok");
        assert_eq!(value["version"], "0.1.0");
        assert_eq!(value["name"], "FerrisFeed");
    }

    #[tokio::test]
    async fn test_health_response_has_required_fields() {
        let resp = health().await;
        let value = resp.0;

        assert!(value.get("status").is_some(), "Response must have a 'status' field");
        assert!(value.get("version").is_some(), "Response must have a 'version' field");
        assert!(value.get("name").is_some(), "Response must have a 'name' field");

        assert_eq!(value["status"], "ok", "Status should be 'ok'");
        assert!(value["version"].as_str().unwrap().len() > 0, "Version string should not be empty");
    }

    #[tokio::test]
    async fn test_hello_response() {
        let body = hello().await;
        assert_eq!(body, "Hello from FerrisFeed!");
    }

    #[tokio::test]
    async fn test_server_responds_on_root() {
        let body = get_root_body().await;
        assert_eq!(body, "Hello from FerrisFeed!");
    }
}
```

Now add the helper function outside the test module, after the health function:

```rust
async fn get_root_body() -> String {
    hello().await.to_string()
}
```

Run the tests:

```
cargo test -p ferrisfeed-backend
```

You should see all four tests pass:

```
running 4 tests
test tests::test_hello_response ... ok
test tests::test_health_response_has_required_fields ... ok
test tests::test_health_response ... ok
test tests::test_server_responds_on_root ... ok

test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Let me explain testing in Rust more thoroughly.

Tests in Rust are functions marked with `#[test]`. When you run `cargo test`, Cargo builds your code in test mode and runs every function with the `#[test]` attribute. Test functions are compiled only when testing. They are excluded from release builds.

For async tests, we use `#[tokio::test]` instead of `#[test]`. The tokio test attribute creates a Tokio runtime and runs the async function on it. This lets us call async functions like `health().await` inside the test.

The `#[cfg(test)]` attribute on the `mod tests` block does something important. It tells Rust to only compile the entire test module when you run tests. When you build the project for release with `cargo build --release`, the entire test module is removed from the binary. This means test code never makes it into your production server.

The `use super::*;` line inside the test module imports everything from the parent module. This gives the tests access to private functions like `health()` and `hello()`. In Rust, tests can access private items from the module where they are defined. This is a special privilege that test modules have.

The `assert_eq!` macro checks that two values are equal. If they are not equal, the test fails and prints both values. The `assert!` macro checks that a boolean expression is true. Both macros can take an optional message string that is displayed if the assertion fails.

Now let me explain the second test, `test_health_response_has_required_fields`, in more detail. This test calls `health().await` and gets the response. Then it uses `value.get("status").is_some()` to check that the JSON object has a field called "status". The `.get()` method on a JSON Value returns `Option<&Value>`. If the field exists, `.get()` returns `Some(...)`. If it does not exist, it returns `None`. The `.is_some()` method returns `true` if the option is `Some`.

The `assert_eq!(value["status"], "ok")` line is a second check. Even though we already checked that the field exists, this line checks that the value is correct. The custom error message "Status should be 'ok'" helps you understand what went wrong if the test fails.

The fifth assertion `value["version"].as_str().unwrap().len() > 0` checks that the version string is not empty. The `.as_str()` method on a JSON Value returns `Option<&str>`. It is `Some` if the value is a string, and `None` if it is something else like a number. The `.unwrap()` crashes the test if it is not a string. Then `.len()` gets the length of the string.

The third test, `test_hello_response`, is straightforward. It calls the hello function directly and checks that the return value equals "Hello from FerrisFeed!".

The fourth test, `test_server_responds_on_root`, uses a helper function `get_root_body`. This function just calls `hello().await` and converts the result to a String. The helper function exists to show the pattern of separating test logic from the actual assertion. In a larger project, helper functions let you reuse test setup code across multiple tests.

Now let us run all the tests one more time and observe the output format:

```
cargo test -p ferrisfeed-backend
```

Cargo prints each test name as it runs followed by "ok" or "FAILED". At the end, it prints a summary with the total count. The `-p ferrisfeed-backend` flag tells Cargo to only run tests for the backend package. Without it, Cargo would also build and run tests for the frontend and tests packages.

You can also run a single test by name:

```
cargo test -p ferrisfeed-backend test_hello_response
```

This runs only the test called `test_hello_response`. The argument is a filter string. Cargo runs all tests whose name contains that string.

You can run all tests in a workspace with:

```
cargo test
```

But the frontend tests will fail because the frontend is not set up for testing yet. For now, always use `-p ferrisfeed-backend` to test only the backend.

There is one more useful flag to know about. If you add `println!` statements inside your tests to debug something, you need to pass `-- --nocapture` to see the output. Run it like this:

```
cargo test -p ferrisfeed-backend -- --nocapture
```

The double dash separates Cargo arguments from test binary arguments. The `--nocapture` flag tells the test runner to print test output to the terminal instead of hiding it. Without this flag, `println!` output from passing tests is hidden. Only failing tests show their output.

You can also run tests in a loop with `cargo watch` to automatically re-run tests when files change. Install it with `cargo install cargo-watch`, then run `cargo watch -x "test -p ferrisfeed-backend"`. Every time you save a file, cargo-watch re-runs the tests. This is useful during development because you get immediate feedback.

### Refactor and Try More

Move the test module into a separate file. Create `backend/tests/health_tests.rs` and move the health endpoint tests there. Use the `use ferrisfeed_backend::*;` syntax to import the functions. You will need to make the functions public.

### Watch Out

If cargo test shows "0 executed" or "no tests found", check that your test function has the `#[tokio::test]` attribute. Without it, Cargo does not recognize the function as a test. Also check that the test module has `#[cfg(test)]` and not something like `#[cfg(not(test))]`.

If a test passes when it should fail, your assertion might be wrong. Double-check the expected values. Use `println!` inside the test to see the actual values. Add a message to your assertions like `assert_eq!(a, b, "expected {} but got {}", a, b)`.

If you get a "runtime" error when using `#[tokio::test]`, make sure tokio is in the `[dependencies]` section of your Cargo.toml, not just `[dev-dependencies]`. The test attribute needs tokio to be available.

---

## What You Learned in Part 0

Let us take a moment to review everything you accomplished.

You learned what FerrisFeed is. It is a federated social media platform with three parts: a PostgreSQL database, a Rust backend using Axum, and a frontend using Leptos. You learned how these three parts communicate with each other over HTTP.

You installed Rust using rustup. You learned how to create a new Rust project with `cargo new`. You learned how to build, run, check, and test your code using Cargo commands. You learned about the Cargo.toml file and what each section does.

You installed PostgreSQL and created a database called `ferrisfeed`. You learned how to start the PostgreSQL server and connect to the database with `psql`. You also installed Node.js for future frontend work.

You created a Cargo workspace with three members. You learned that the workspace root Cargo.toml lists all members and that each member has its own Cargo.toml and src directory. You learned how to build individual workspace members with the `-p` flag.

You wrote a working Axum HTTP server with two endpoints. The root endpoint returns "Hello from FerrisFeed!" as plain text. The health endpoint returns a JSON object with status, version, and name fields. You learned how to use the Router to map URLs to handler functions. You learned how to start the server on port 8080 and test it with curl.

You created a Leptos frontend skeleton. The frontend compiles to WebAssembly and renders a simple greeting. You learned that the frontend build pipeline will be set up in a later part.

You wrote four unit tests for the health and hello endpoints. You learned about the Red-Green-Refactor pattern. You learned how `#[cfg(test)]`, `#[tokio::test]`, and `assert_eq!` work. You learned the difference between unit tests, which test functions directly, and integration tests, which test the full server.

Here is a checklist of everything you have installed and working:

- [ ] Rust and Cargo installed (rustc --version, cargo --version)
- [ ] PostgreSQL installed and running (psql --version)
- [ ] Node.js installed (node --version)
- [ ] Cargo workspace with three members (cargo build succeeds)
- [ ] Axum server with health endpoint (cargo run -p ferrisfeed-backend)
- [ ] Health endpoint returns correct JSON (curl http://localhost:8080/api/health)
- [ ] Leptos frontend compiles (cargo check -p ferrisfeed-frontend)
- [ ] Unit tests pass (cargo test -p ferrisfeed-backend)

Tick each box by running the command shown. If anything is missing, go back and fix it before moving on to Part 1.

### Looking Ahead

In Part 1, you will connect your backend to PostgreSQL. You will create database tables for users, communities, and posts. You will write SQLx migrations and run them automatically when the server starts. You will write integration tests that verify the database connection works.

The pattern stays the same. Each chapter starts with a failing test. You write just enough code to pass it. Then you refactor. By the end of Part 1, your FerrisFeed server will be reading and writing real data from PostgreSQL.

You now have a solid foundation. Every piece of software you need is installed. Your project structure is set up. Your first endpoint is working and tested. You are ready to start building real features.
