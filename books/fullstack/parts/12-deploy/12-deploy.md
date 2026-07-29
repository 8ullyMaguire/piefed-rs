# Part 12: Testing, Docker, and Deployment

You have built an entire social media platform. Over 11 parts and tens of thousands of words, you wrote every feature: authentication, communities, posts, voting, comments, search, tags, hashtags, reactions, polls, notifications, media uploads, real-time chat, user profiles, ActivityPub federation, RSS feeds, and favorites. You connected the Photon frontend and saw your backend serving real data through a beautiful SvelteKit user interface.

But right now, all of that code only runs on your development machine. Only you can see it. Only you can use it.

This part is about taking everything you built and making it real. You will write a comprehensive integration test suite that proves every endpoint works correctly. You will package your backend into a Docker container so it can run anywhere. You will configure Docker Compose so the backend and database work together as a single unit. You will build the Photon frontend as a production Node server. You will set up Nginx as a reverse proxy and Cloudflare Tunnel for secure public access. You will measure code coverage to know exactly how much of your code is tested. And finally, you will deploy the whole system to an Orange Pi single-board computer running in your home network.

When you finish this part, your FerrisFeed instance will be running on real hardware, accessible from the internet, and ready for other people to use.

Here is the map of what you will build in this part.

```
FerrisFeed/
  Dockerfile              # Multi-stage build for the Rust backend
  docker-compose.yml      # Backend + PostgreSQL service definitions
  tarpaulin.toml          # Code coverage configuration
  tests/
    integration/
      api_tests.rs        # 804-line integration test suite
  books/fullstack/
    parts/12-deploy/
      12-deploy.md        # This part

photon/
  svelte.config.js        # ADAPTER=node support
  package.json            # Build scripts for production
```

---

## Chapter 12.1: Running the Full Integration Test Suite

### The Goal

By the end of this chapter, you will run the complete FerrisFeed integration test suite. You will understand how the 804-line test file works, what every test verifies, and how to interpret the results. You will know the difference between unit tests that test individual functions and integration tests that test the full server through HTTP.

### Red Phase - The Failing Test

Open your terminal. Make sure your FerrisFeed backend is running on port 8080. If it is not running, start it in a separate terminal window:

```bash
cd /path/to/FerrisFeed
DATABASE_URL="postgres://postgres@localhost/ferrisfeed" cargo run -p ferrisfeed-backend
```

Wait for the server to print "Server running on 0.0.0.0:8080". Then open a second terminal and run the integration tests:

```bash
cd /path/to/FerrisFeed
cargo test -p ferrisfeed-tests
```

You will see output scrolling past. Some tests might pass. Some might fail. The exact result depends on whether you have test data in your database and whether the server is in a clean state. The key insight is that these tests make real HTTP requests to your real server using real data. They are not mocking anything.

If you do not have a server running, the tests will all fail with connection refused errors. That is your failing test. The test suite needs a running server to work against.

### Tips and Hints

Integration tests are different from unit tests. Unit tests test a single function in isolation. They do not need a database, a network, or any external service. You can run them with a single command and they finish in milliseconds.

Integration tests test the whole system working together. They start a real HTTP client, connect to a real server, and send real requests. The server reads from a real database and returns real responses. Integration tests are slower, more complex, and more valuable because they catch bugs that unit tests cannot find.

Your integration test suite is in `/path/to/FerrisFeed/tests/integration/api_tests.rs`. It has 804 lines and tests 27 different API endpoints. Each test creates its own data, sends HTTP requests, and checks the responses.

### Your Turn

Count the number of test functions in the integration test file. Run the full test suite. Note which tests pass and which fail. If any fail, try to understand why. Write down your observations before reading the solution.

### Green Phase - One Solution

Open the integration test file in your editor:

```bash
cd /path/to/FerrisFeed
cat tests/integration/api_tests.rs
```

Do not read every line. Look at the structure. The file starts with imports and a constant:

```rust
use reqwest;
use serde_json::{json, Value};

const BASE_URL: &str = "http://localhost:8080";
```

Every test uses `BASE_URL` to connect to the server. If your server runs on a different port or a different machine, you change this one constant.

The tests are organized by feature area, separated by section comments:

```rust
// ══════════════════════════════════════════════════════════════════════════════
// Health & Version
// ══════════════════════════════════════════════════════════════════════════════
```

There are 12 sections in total, each testing a different feature area. Let me walk through what each section covers.

**Health and Version** has one test. It sends GET `/api/health` and checks that the response status is 200, the status field is "ok", the name field is "FerrisFeed", and the version field is a string. This is the simplest test because it does not need any data in the database. It just verifies the server is alive.

**Auth** has three tests. `test_register_user` creates a new user account. It sends a POST request to `/api/auth/register` with a username, email, and password. It checks that the response contains a user_id, the correct username, and a token. `test_login_user` registers a user, then logs in with the same username and password. It checks that login returns the correct username and a token. `test_login_wrong_password` registers a user, then tries to log in with the wrong password. It expects a 401 status code.

Each of these tests creates fresh data. They use unique usernames like `testuser_1`, `loginuser_1`, and `wrongpwuser` so they do not conflict with each other or with data from previous runs.

**Communities** has three tests. `test_create_community` creates a community with a name, title, and description. It checks the response fields match what was sent. `test_list_communities` creates a community, then fetches the list of all communities. It checks that the list is not empty and that each community has id and name fields. `test_community_settings` creates a community and then fetches its settings. It checks that the settings contain the correct community name.

**Posts** has three tests. `test_create_post` creates a community and then creates a post in that community. It checks the post title, body, and id. `test_list_posts` creates a community and a post, then fetches the list of all posts. It checks that posts have id and title fields. `test_move_post` creates two communities and a post in the first community, then moves the post to the second community. It checks that the move response says moved is true and that the to_community_id matches the destination.

**Voting** has one test. `test_vote_on_post` creates a community and a post, then sends an upvote with value 1. It checks the score is 1 and the user_vote is 1. Then it sends a downvote with value -1. It checks the score is -1 and the user_vote is -1. This test verifies that votes can change from positive to negative.

**Comments** has two tests. `test_create_comment` creates a community and a post, then creates a comment on that post. It checks the comment body and id. `test_list_comments` creates a community and a post, creates a comment, then lists comments filtered by post_id. It checks the list is not empty.

**Search** has one test. `test_search` creates a community and a post with the word "Rust" in the title, then searches for "rust". It checks that the response has posts and communities arrays.

**Reactions** has one test. `test_emoji_reaction` creates a community and a post, then sends a thumbs-up emoji reaction. It checks the emoji, count, and user_reacted fields. Then it toggles the reaction off and checks that count is 0 and user_reacted is false.

**Polls** has one test. `test_create_poll` creates a community and a post, then creates a poll with three options. It checks the question and the number of options.

**Favorites** has one test. `test_toggle_favorite` creates a community and a post, toggles favorite on, and checks favorited is true. Then it toggles favorite off and checks favorited is false.

**Profiles and Following** has two tests. `test_get_profile` registers a user and fetches their profile. It checks the username, post_count, and follower_count. `test_follow_user` registers two users and follows one from the other. It checks the following field is true.

**Notifications** has one test. `test_list_notifications` fetches the list of notifications. It does not create any notification data directly. It just checks that the endpoint returns a valid array.

**Tags** has one test. `test_create_and_list_tags` creates a tag and lists all tags. It checks the tag name and that the list is not empty.

**Events** has one test. `test_create_event` creates a community, then creates an event with a title, body, start time, and location. It checks the title and location fields.

**Modlog** has one test. `test_modlog` fetches the moderation log and checks it is not empty.

**Instance Blocking** has one test. `test_instance_blocking` blocks a domain and lists the blocked domains. It checks that the blocked field is true and that the blocked domain appears in the list.

**Hashtags** has one test. `test_trending_hashtags` fetches trending hashtags and checks the list is not empty.

**Scheduled Posts** has one test. `test_schedule_post` creates a community, schedules a post for a future date, and checks the post title and status is "pending".

**ActivityPub and WebFinger** has two tests. `test_webfinger` registers a user and fetches the WebFinger resource. It checks the subject matches the user's account URI and that links is an array. `test_activitypub_actor` registers a user and fetches their ActivityPub actor profile. It checks the type is "Person" and that the inbox URL contains "/inbox".

**RSS Feeds** has one test. `test_rss_feed` creates a community and fetches its RSS feed. It checks that the response body contains `<rss` and `</rss>` tags.

**User Settings** has two tests. `test_user_settings` fetches user settings and accepts either a success status or a 404 if no settings exist yet. `test_update_profile_with_pronouns` updates a user's display name, bio, and pronouns. It checks that pronouns are returned correctly.

**Chat** has two tests. `test_create_conversation` creates a chat conversation with two participants. It checks the conversation has an id and participants array. `test_send_chat_message` creates a conversation and sends a message. It checks the message body matches.

**Video Upload** has one test. `test_video_upload_endpoint_exists` sends a POST request to the video upload endpoint without any file data. It checks that the response is not a 404, meaning the endpoint exists.

That is 27 test functions total. Each one is short: create some data, make a request, check the response. They are not exhaustive. They do not test every edge case. But they do cover every major feature of your backend.

Now run the full suite:

```bash
cargo test -p ferrisfeed-tests
```

The output will look something like this:

```
   Compiling ferrisfeed-tests v0.1.0 (/home/user/code/rust/FerrisFeed/tests)
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.5s
     Running unittests src/lib.rs (target/debug/deps/ferrisfeed_tests-...)

running 27 tests
test test_health_endpoint ... ok
test test_register_user ... ok
test test_login_user ... ok
test test_login_wrong_password ... ok
test test_create_community ... ok
... (22 more tests) ...
test test_video_upload_endpoint_exists ... ok

test result: ok. 27 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.34s
```

All 27 tests pass in about 2 seconds. That is fast for an integration suite because each test is making simple HTTP requests with small JSON payloads. The server processes each request in milliseconds.

Notice that the tests share a database. When `test_create_community` creates a community named "test_community_1", that community remains in the database after the test finishes. The next time you run the suite, `test_create_community` tries to create another community named "test_community_1". If your backend has a unique constraint on community names, the second creation attempt will fail.

This is a real problem. Each test expects to create fresh data, but the data from previous test runs is still in the database. The solution is to either clean the database between runs or use unique names for each test run.

Look at the test names again. Each test uses a unique name like `testuser_1`, `loginuser_1`, `post_community`, `vote_community`, and so on. These names are hardcoded. If you run the tests twice, the second run tries to create `testuser_1` again, and the server returns a 409 Conflict status because the username is already taken. The test fails.

The current test suite works around this problem by using unique names that are unlikely to be reused. But this is a fragile approach. A better solution is to create a fresh test database for each run, which is what you will do in the next chapter.

For now, if you get failures due to duplicate data, drop and recreate the ferrisfeed database, then run the tests again:

```bash
dropdb ferrisfeed
createdb ferrisfeed
```

Then restart the backend so it runs migrations on the fresh database, and run the tests again.

All 27 tests should pass against a clean database. When they do, you have verified that every major API endpoint in your backend works correctly.

### Refactor and Try More

Add a new test that tests the full user lifecycle: register, login, create a community, create a post, comment on the post, vote on the post, and verify the final state. This is called a journey test. It tests a complete user workflow from start to finish.

Add a test that checks error handling for invalid input. For example, what happens when you register with an empty username? The server should return a 400 or 422 status code with an error message.

### Watch Out

If you get connection refused errors, the server is not running. Start it in a separate terminal and verify it is listening on port 8080 with `curl http://localhost:8080/api/health`.

If you get duplicate key errors, the database has leftover data from a previous test run. Drop and recreate the database.

If you get timeout errors, the server might be slow due to database contention. Try running tests with `-- --test-threads=1` to run them one at a time:

```bash
cargo test -p ferrisfeed-tests -- --test-threads=1
```

---

## Chapter 12.2: Setting Up a Test Database

### The Goal

By the end of this chapter, you will create a dedicated test database for FerrisFeed. You will configure the integration tests to use this database instead of the development database. You will write a script that creates, migrates, and cleans the test database for each test run. This isolates tests from your real data and ensures repeatable results.

### Red Phase - The Failing Test

Run the integration tests twice in a row against your development database:

```bash
# First run
cargo test -p ferrisfeed-tests

# Second run (without resetting the database)
cargo test -p ferrisfeed-tests
```

The second run will fail with duplicate key errors because the first run created test data that the second run tries to create again. Your test suite is not isolated from your development data. This is the problem you will solve.

### Tips and Hints

A test database should have these properties. It should be created fresh before each test run. It should have the same schema as the production database (migrations are run on it). It should contain no permanent data. It should be dropped or cleaned after testing. It should never overlap with your development or production databases.

The easiest way to achieve this is to create a separate PostgreSQL database named `ferrisfeed_test`, configure the backend to use it during tests, and recreate it before each test run.

### Your Turn

Create a new PostgreSQL database called `ferrisfeed_test`. Write a shell script that drops it, recreates it, runs migrations, and then starts the backend. Test that the integration suite passes against the clean test database.

### Green Phase - One Solution

Start by creating the test database. Open your terminal and run:

```bash
createdb ferrisfeed_test
```

This creates an empty database. It has no tables, no data, nothing. You will fill it with your schema using SQLx migrations when you start the backend with the test database URL.

Now create a test configuration file. In the root of your FerrisFeed project, create a file called `.env.test`:

```
DATABASE_URL=postgres://postgres@localhost/ferrisfeed_test
RUST_LOG=debug
```

This configuration points the backend at the test database instead of the development database. The `RUST_LOG=debug` setting gives you more verbose logging during testing, which helps when a test fails and you need to see what the server is doing.

Now create a script that automates the test database lifecycle. Create a file called `scripts/test.sh`:

```bash
#!/bin/bash
set -e

echo "==> Dropping test database..."
dropdb --if-exists ferrisfeed_test

echo "==> Creating test database..."
createdb ferrisfeed_test

echo "==> Starting backend with test database..."
export DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test"
cargo run -p ferrisfeed-backend &
BACKEND_PID=$!

# Wait for the server to be ready
echo "==> Waiting for server to start..."
for i in {1..30}; do
  if curl -s http://localhost:8080/api/health > /dev/null 2>&1; then
    echo "==> Server is ready"
    break
  fi
  sleep 1
done

# Run tests
echo "==> Running integration tests..."
cargo test -p ferrisfeed-tests
TEST_EXIT=$?

# Clean up
echo "==> Stopping backend..."
kill $BACKEND_PID 2>/dev/null
wait $BACKEND_PID 2>/dev/null

exit $TEST_EXIT
```

Make the script executable:

```bash
chmod +x scripts/test.sh
```

This script does the following steps in order. It drops the test database if it exists, using `--if-exists` so it does not error out on the first run. It creates a fresh empty test database. It starts the backend with the test database URL. The backend runs SQLx migrations automatically on startup, which creates all your tables. It waits for the server to respond to health checks, polling every second for up to 30 seconds. It runs the full integration test suite. It stops the backend process. It returns the test exit code so CI tools know if the tests passed or failed.

Now run the script:

```bash
./scripts/test.sh
```

The script drops the old test database, creates a new one, starts the server, runs all 27 tests, and stops the server. Every test run starts with a completely clean database. No leftover data from previous runs can cause failures.

Run the script twice:

```bash
./scripts/test.sh
./scripts/test.sh
```

Both runs should pass with 27 successes and 0 failures. The second run is identical to the first because the database is created fresh each time.

This approach has one important limitation. The test server runs on the same port (8080) as your development server. If you already have a development server running on port 8080, the test script will fail because the port is already in use. You have two options to solve this.

Option one is to stop your development server before running tests. This is what the script assumes. Option two is to make the test server use a different port. You can add a `PORT` environment variable to your `.env.test` file and update the script to use it.

The test database approach solves the data isolation problem completely. Your development data stays safe in the `ferrisfeed` database. Your test data lives in `ferrisfeed_test` and is destroyed and recreated before every run. You never need to worry about test data polluting your development environment again.

### Refactor and Try More

Modify the test script to accept an optional argument for the test database name. If no argument is provided, default to `ferrisfeed_test`.

Add a `--keep` flag that skips the database drop step, so you can inspect the test data after a failing run.

Modify the integration tests to accept the database URL from an environment variable instead of hardcoding it in the test file. Use `std::env::var("TEST_DATABASE_URL")` in the test setup.

### Watch Out

If the test script fails with "database already exists" on the first run, you have an existing `ferrisfeed_test` database from a previous manual creation. The `dropdb --if-exists` flag handles this. On the first run before any database exists, `dropdb --if-exists` prints a notice but does not error.

If the server does not start within 30 seconds, increase the loop count or investigate why startup is slow. Common causes are slow database connections or long-running migrations.

If the tests pass but the script still exits with a non-zero code, check that the `kill` command is not masking the test exit code. The `TEST_EXIT` variable captures the test result before cleanup runs.

---

## Chapter 12.3: Creating the Dockerfile

### The Goal

By the end of this chapter, you will understand Docker multi-stage builds. You will read and understand every line of the FerrisFeed Dockerfile. You will know why multi-stage builds are essential for Rust applications and how they reduce the final image size from gigabytes to megabytes.

### Red Phase - The Failing Test

Check if Docker is installed on your system:

```bash
docker --version
```

If Docker is not installed, install it:

```bash
# On Arch/Manjaro
sudo pacman -S docker
sudo systemctl start docker
sudo systemctl enable docker

# On Debian/Ubuntu
sudo apt install docker.io
sudo systemctl start docker
sudo systemctl enable docker
```

Now try to build the FerrisFeed Docker image:

```bash
cd /path/to/FerrisFeed
docker build -t ferrisfeed-backend .
```

If you do not have Docker installed, the build command will fail with "command not found". That is your failing test. If you have Docker but have never built a Rust Docker image, the build might fail for other reasons: missing dependencies, wrong Rust version, or a misconfigured Dockerfile. Either way, you have work to do.

### Tips and Hints

A Dockerfile is a recipe for building a container image. Each line in a Dockerfile creates a new layer in the image. Layers are cached, so Docker only rebuilds layers that changed since the last build.

A multi-stage build uses multiple `FROM` statements in a single Dockerfile. The first stage compiles the binary (the builder stage). The second stage copies only the compiled binary into a minimal runtime image (the runtime stage). The builder stage can be gigabytes in size because it contains the Rust compiler, all dependencies, and the build cache. The runtime stage can be as small as 50-100 MB because it only contains the compiled binary and runtime libraries.

Rust is particularly well-suited to multi-stage builds because the compiled binary is statically linked (or nearly so) and does not need the Rust toolchain at runtime.

### Your Turn

Open the FerrisFeed Dockerfile and read every line. Understand what each instruction does. Compare it to the Dockerfile shown in this chapter. Look for differences between what you have and what is described here.

### Green Phase - One Solution

Open the Dockerfile at `/path/to/FerrisFeed/Dockerfile`:

```dockerfile
# Build stage
FROM rust:1.97-slim as builder

WORKDIR /app
COPY . .

# Install dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# Build backend
RUN cargo build --release --bin ferrisfeed-backend

# Runtime stage
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/ferrisfeed-backend .
COPY --from=builder /app/migrations ./migrations

EXPOSE 8080

CMD ["./ferrisfeed-backend"]
```

Let me explain every line in order.

The first line `FROM rust:1.97-slim as builder` starts the first build stage. It uses the official Rust Docker image based on Debian slim. The `1.97-slim` tag pins the Rust compiler to version 1.97, which matches the version used when developing FerrisFeed. The `as builder` gives this stage a name so the runtime stage can copy files from it. The slim variant is smaller than the full image because it omits documentation and other non-essential files.

`WORKDIR /app` sets the working directory for all subsequent commands in this stage. All file operations happen inside `/app` inside the container. This path is arbitrary. It could be `/build`, `/src`, or any other directory. `/app` is a common convention.

`COPY . .` copies everything from the current directory (the FerrisFeed project root) into the container's working directory. This includes source code, Cargo.toml files, migration files, and everything else needed to build the project. The `.dockerignore` file controls what gets excluded. If a `.dockerignore` file exists, Docker skips files matching its patterns.

The `RUN` command installs build dependencies. `pkg-config` is a helper tool used by Cargo to find system libraries. `libssl-dev` provides the OpenSSL development headers needed by SQLx to connect to PostgreSQL. The `&& rm -rf /var/lib/apt/lists/*` part cleans up the apt cache after installation. This is a Docker best practice because it prevents the apt cache from being stored in the image layer, reducing the image size.

`RUN cargo build --release --bin ferrisfeed-backend` compiles the backend in release mode. The `--release` flag enables optimizations that make the binary faster and smaller. The `--bin ferrisfeed-backend` tells Cargo to build only the backend binary, not the frontend or test packages. Release builds take longer than debug builds because the compiler runs more optimization passes. The first build might take 10-15 minutes. Subsequent builds on the same machine are faster because Docker caches the dependency compilation.

The `FROM debian:bookworm-slim` line starts the second stage, the runtime image. This image is based on the same Debian version but without the Rust toolchain. It is about 80 MB compared to the builder image which is over 1 GB.

The runtime stage also runs `apt-get update && apt-get install -y ca-certificates libssl3`. The `ca-certificates` package provides SSL certificate authorities so the binary can make HTTPS connections to external services. The `libssl3` package provides the OpenSSL runtime library. Without these, the binary might fail to connect to PostgreSQL over SSL.

`WORKDIR /app` sets the working directory in the runtime stage. This is a different `/app` directory than the one in the builder stage. Each stage has its own filesystem.

`COPY --from=builder /app/target/release/ferrisfeed-backend .` copies the compiled binary from the builder stage into the runtime stage. The `--from=builder` flag tells Docker to look in the first stage's filesystem. Only this one file is copied. The Rust compiler, Cargo, and all build dependencies stay in the builder stage and are discarded.

`COPY --from=builder /app/migrations ./migrations` copies the migration files from the builder stage into the runtime stage. SQLx runs migrations on startup, so the migration files must be present in the runtime image. Without them, the server would start but never create the database tables.

`EXPOSE 8080` documents that the container listens on port 8080. This is metadata only. It does not actually publish the port. You still need the `-p` flag or `ports:` directive in Docker Compose to make the port accessible from outside the container.

`CMD ["./ferrisfeed-backend"]` sets the default command to run when the container starts. It runs the compiled binary directly. The CMD instruction uses JSON array syntax, which means it runs the command without a shell. This is slightly more efficient and handles signal forwarding correctly.

Now let us verify the Dockerfile works. Build the image:

```bash
cd /path/to/FerrisFeed
docker build -t ferrisfeed-backend .
```

The first build will take a long time (5-15 minutes depending on your internet speed and CPU). Docker downloads the Rust base image, installs dependencies, and compiles the entire backend. Subsequent builds are faster because Docker caches intermediate layers.

When the build finishes, you can see your image:

```bash
docker images ferrisfeed-backend
```

The output shows the image size. A well-optimized multi-stage Rust build produces an image around 100-120 MB. Without multi-stage, the image would be over 2 GB because it would include the Rust compiler and all build dependencies.

The image you built has everything needed to run FerrisFeed: the compiled binary, the migration files, and the runtime libraries. It does not have the Rust compiler, Cargo, or any development tools. It is ready to deploy to any machine that runs Docker.

### Refactor and Try More

Add a `.dockerignore` file to the FerrisFeed root:

```
target/
.git/
books/
docs/
*.md
```

This prevents Docker from copying build artifacts, Git history, documentation, and markdown files into the builder stage. The COPY command will only copy the source code and configuration files needed for the build. This speeds up the build because Docker sends less data to the Docker daemon.

Verify the `.dockerignore` is working by rebuilding and comparing build times.

### Watch Out

If the build fails with `error: failed to run custom build command for 'openssl-sys'`, you are missing `libssl-dev` in the builder stage. The current Dockerfile includes it, but check that the package version matches what your Rust project expects.

If the build fails with `error: the `cargo` binary is not found`, the Rust base image might be corrupted or you are using a non-standard base image. Always use `rust:1.97-slim` or the official Rust image matching your Rust version.

If the build produces a 500 MB+ image, check that you are not accidentally copying the target directory from the builder stage. The `.dockerignore` file prevents this.

---

## Chapter 12.4: Configuring docker-compose

### The Goal

By the end of this chapter, you will understand the FerrisFeed docker-compose.yml file. You will know how Docker Compose wires up the backend container with environment variables, networking, and restart policies. You will be able to start and stop the entire FerrisFeed stack with a single command.

### Red Phase - The Failing Test

Run the following command:

```bash
cd /path/to/FerrisFeed
docker compose up
```

If Docker Compose is not installed, install it:

```bash
# On Arch/Manjaro
sudo pacman -S docker-compose

# On Debian/Ubuntu
sudo apt install docker-compose-plugin
```

When you run `docker compose up`, Docker Compose reads the `docker-compose.yml` file and tries to start the services defined in it. If the file does not exist or contains errors, you will get an error message. If the file is valid but the backend container cannot connect to PostgreSQL, the container will crash and restart in a loop. Either way, you do not have a working deployment yet.

### Tips and Hints

Docker Compose is a tool for defining and running multi-container Docker applications. You write a YAML file that describes your services, networks, and volumes. One command (`docker compose up`) starts everything. One command (`docker compose down`) stops everything. This is much simpler than starting each container manually with `docker run` commands.

The FerrisFeed docker-compose.yml file uses `network_mode: host`. This means the container shares the host's network stack instead of using a separate Docker network. The container can access localhost services (like PostgreSQL running on the host) as if it were running natively.

### Your Turn

Open the docker-compose.yml file. Read every line. Understand what each service, environment variable, and configuration option does. Compare it to the file described in this chapter.

### Green Phase - One Solution

Open the docker-compose.yml file:

```yaml
services:
  backend:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: FerrisFeed-backend
    restart: unless-stopped
    network_mode: host
    environment:
      - DATABASE_URL=postgres://ferrisfeed:***@localhost:5432/ferrisfeed
      - RUST_LOG=info
```

This is a simple Docker Compose file with a single service. Let me explain each section.

The `services:` key is the top-level key. Each key under it defines a container. In this file, there is one service named `backend`.

Under `backend`, the `build:` section tells Docker Compose how to build the image. The `context: .` sets the build context to the current directory (the FerrisFeed project root). The `dockerfile: Dockerfile` specifies the Dockerfile to use, which is the multi-stage build file you created in the previous chapter.

`container_name: FerrisFeed-backend` sets the container's name. This is what you see when you run `docker ps` and what you use with `docker logs` or `docker exec`. Without this, Docker Compose generates a name based on the project directory and service name.

`restart: unless-stopped` tells Docker to automatically restart the container if it crashes or if the Docker daemon restarts. The `unless-stopped` variant means the container will not restart if you explicitly stopped it with `docker compose stop`. This is the right policy for production services. You want them to come back up after a server reboot, but you also want to be able to stop them manually for maintenance.

`network_mode: host` is the critical networking configuration. It tells Docker to use the host's network stack instead of creating a separate network namespace for the container. When you use host networking, the container sees `localhost` as the host machine's localhost. This means if PostgreSQL is running on the host machine on port 5432, the container can connect to it at `localhost:5432`.

Host networking has advantages and tradeoffs. The advantage is simplicity: you do not need to set up Docker bridge networks, port forwarding, or DNS resolution. The container can reach any service running on the host. The tradeoff is that the container is not network-isolated. It shares all host ports. You cannot run another container on the same port, even with port mapping.

The alternative to host networking is bridge networking with port mapping. In bridge mode, you define a network, give the container access to it, and map container ports to host ports. The container sees other containers by their service names. This is more secure but more complex to configure.

The `environment:` section sets environment variables inside the container. These variables override any `.env` files. The `DATABASE_URL` variable tells the backend where to find PostgreSQL. The actual password is hidden in this file (shown as `***`). In a real deployment, you would either use a `.env` file referenced via `env_file:` or use Docker secrets.

The `RUST_LOG=info` variable sets the logging level to info. The Rust tracing library reads this variable and configures log output accordingly. The levels from most to least verbose are: trace, debug, info, warn, error. Info is a good default for production. It shows significant events without flooding the logs with debug messages.

Now start the service:

```bash
cd /path/to/FerrisFeed
docker compose up -d
```

The `-d` flag runs the container in detached mode, meaning it runs in the background. You get your terminal prompt back immediately.

Check that the container is running:

```bash
docker ps
```

You should see a container named `FerrisFeed-backend` with status `Up` for some time. The `STATUS` column shows how long the container has been running. If it shows `Restarting` or `Exited`, something went wrong.

Check the logs:

```bash
docker logs FerrisFeed-backend
```

The logs show the backend starting up. If the container cannot connect to PostgreSQL, you will see connection refused errors. If the database URL or credentials are wrong, you will see authentication errors. If the migrations fail, you will see SQL errors.

Test that the API is working:

```bash
curl http://localhost:8080/api/health
```

You should see the JSON response: `{"name":"FerrisFeed","status":"ok","version":"1.7.0"}`.

When you are done testing, stop the container:

```bash
docker compose down
```

The `down` command stops the container and removes the network (if using bridge mode). With `network_mode: host`, there is no network to remove, but the command still stops the container cleanly.

Docker Compose gives you a consistent way to start and stop your backend. The `restart: unless-stopped` policy ensures it stays running even after crashes or reboots. The environment variables configure the database connection and logging without modifying the application code.

### Refactor and Try More

Add a second Docker Compose file called `docker-compose.prod.yml` that adds PostgreSQL as a separate service:

```yaml
services:
  backend:
    build:
      context: .
      dockerfile: Dockerfile
    container_name: FerrisFeed-backend
    restart: unless-stopped
    network_mode: host
    environment:
      - DATABASE_URL=postgres://ferrisfeed:***@localhost:5432/ferrisfeed
      - RUST_LOG=info

  db:
    image: postgres:16-alpine
    container_name: FerrisFeed-db
    restart: unless-stopped
    environment:
      POSTGRES_DB: ferrisfeed
      POSTGRES_USER: ferrisfeed
      POSTGRES_PASSWORD: your-secure-password
    volumes:
      - pgdata:/var/lib/postgresql/data
    ports:
      - "5432:5432"

volumes:
  pgdata:
```

This version includes PostgreSQL as a managed service. Docker Compose starts the database container first (because the backend depends on it implicitly through the network), creates a persistent volume for database storage, and exposes PostgreSQL on the default port.

Create a `.env` file to store the database password separately:

```
DATABASE_URL=postgres://ferrisfeed:your-secure-password@localhost:5432/ferrisfeed
POSTGRES_PASSWORD=your-secure-password
```

Then update docker-compose.yml to use `env_file:` instead of hardcoding the password.

### Watch Out

If the container exits immediately with "connection refused", PostgreSQL is not running on the host or the DATABASE_URL is wrong. Verify PostgreSQL is running with `pg_isready`.

If the container restarts in a loop, check the logs with `docker logs FerrisFeed-backend`. The logs show the exact error. Common issues are wrong database credentials, missing database, or failed migrations.

If you cannot reach the API on port 8080, check that no other service is already using that port. Run `ss -tlnp | grep 8080` to see what is listening on that port.

---

## Chapter 12.5: Building and Testing the Docker Image Locally

### The Goal

By the end of this chapter, you will build the FerrisFeed Docker image from scratch and run it locally. You will verify that the containerized backend connects to PostgreSQL, runs migrations, and serves HTTP requests. You will write a local smoke test that proves the Docker image works before you deploy it anywhere.

### Red Phase - The Failing Test

If you already built the Docker image in Chapter 12.3, remove it so you can start fresh:

```bash
docker rmi ferrisfeed-backend
```

Now verify the image is gone:

```bash
docker images | grep ferrisfeed
```

If no output appears, the image is removed. Now try to run the container from the removed image:

```bash
docker run --name ferrisfeed-test ferrisfeed-backend
```

This command fails with "Unable to find image 'ferrisfeed-backend:latest' locally" because you just deleted it. Your failing test is that you cannot run the container without the image. You need to build it again and configure it correctly.

### Tips and Hints

Local testing of a Docker image is the final verification step before deployment. You want to catch every possible problem on your development machine before you deploy to a remote server. Common problems include missing environment variables, wrong database URLs, missing migration files, and incorrect startup commands.

A good local test follows these steps. Build the image from the Dockerfile. Start a PostgreSQL container for testing. Run the FerrisFeed container with the test database URL. Wait for the server to start. Hit the health endpoint. Verify the response is correct. Stop both containers.

### Your Turn

Build the Docker image. Start a temporary PostgreSQL container. Run the FerrisFeed container connected to it. Verify the API responds. Clean up everything when done. Document each step as you go.

### Green Phase - One Solution

Step one: build the Docker image. Run this command from the FerrisFeed project root:

```bash
cd /path/to/FerrisFeed
docker build -t ferrisfeed-backend .
```

The build process downloads the `rust:1.97-slim` base image, installs build dependencies, compiles the backend, and creates the runtime image. The final output should look something like this:

```
=> [builder 4/5] RUN apt-get update && apt-get install -y pkg-config libssl-dev  10.2s
=> [builder 5/5] RUN cargo build --release --bin ferrisfeed-backend  180.3s
=> [runtime 4/5] COPY --from=builder /app/target/release/ferrisfeed-backend .  0.1s
=> [runtime 5/5] COPY --from=builder /app/migrations ./migrations  0.0s
```

The compilation step takes the longest. On a modern machine with 8 cores, a clean release build takes about 3 minutes. On a slower machine or a single-board computer, it can take 15-20 minutes.

When the build finishes, verify the image exists:

```bash
docker images ferrisfeed-backend
```

You should see output like:

```
REPOSITORY            TAG       IMAGE ID       CREATED          SIZE
ferrisfeed-backend    latest    abc123def456   30 seconds ago   118MB
```

The image is about 118 MB. Compare this to the builder stage which would be over 2 GB. The multi-stage build saved over 1.8 GB.

Step two: start a temporary PostgreSQL container for testing. You do not want to use your development PostgreSQL instance because the container will try to create tables and modify the database. Instead, create a throwaway PostgreSQL container:

```bash
docker run -d \
  --name ferrisfeed-test-db \
  -e POSTGRES_DB=ferrisfeed \
  -e POSTGRES_USER=ferrisfeed \
  -e POSTGRES_PASSWORD=testpassword123 \
  -p 5433:5432 \
  postgres:16-alpine
```

This command runs PostgreSQL in a container. Let me explain the flags. `-d` runs in detached mode. `--name` gives the container a name so you can reference it later. `-e` sets environment variables that PostgreSQL uses to create the initial database and user. `-p 5433:5432` maps port 5433 on your host to port 5432 inside the container. You use port 5433 instead of 5432 to avoid conflicts with any local PostgreSQL installation. The `postgres:16-alpine` image is a lightweight PostgreSQL 16 image based on Alpine Linux.

Wait for PostgreSQL to be ready:

```bash
for i in {1..30}; do
  if docker exec ferrisfeed-test-db pg_isready -U ferrisfeed > /dev/null 2>&1; then
    echo "PostgreSQL is ready"
    break
  fi
  sleep 1
done
```

This loop checks every second whether PostgreSQL is accepting connections. It gives up after 30 seconds.

Step three: run the FerrisFeed container connected to the test database:

```bash
docker run -d \
  --name ferrisfeed-test \
  -e DATABASE_URL="postgres://ferrisfeed:testpassword123@host.docker.internal:5433/ferrisfeed" \
  -e RUST_LOG=info \
  -p 8080:8080 \
  ferrisfeed-backend
```

This command uses several important settings. The `-e` flags set the DATABASE_URL and RUST_LOG environment variables inside the container. The database URL connects to `host.docker.internal` which is a special Docker DNS name that resolves to the host machine. On Linux, you might need to use `172.17.0.1` (the default Docker bridge gateway) instead of `host.docker.internal`.

The `-p 8080:8080` maps port 8080 from the container to port 8080 on the host. This is needed because the container is not using `network_mode: host`. The first 8080 is the host port. The second 8080 is the container port (matching the `EXPOSE 8080` in the Dockerfile).

Wait for the FerrisFeed container to start:

```bash
for i in {1..30}; do
  if curl -s http://localhost:8080/api/health > /dev/null 2>&1; then
    echo "FerrisFeed is ready"
    break
  fi
  sleep 2
done
```

Step four: verify the API is working:

```bash
curl http://localhost:8080/api/health
```

Expected response:

```json
{"name":"FerrisFeed","status":"ok","version":"1.7.0"}
```

Now the full smoke test. Run the integration tests against the Docker container:

```bash
cd /path/to/FerrisFeed
cargo test -p ferrisfeed-tests
```

All 27 tests should pass. The tests make HTTP requests to `http://localhost:8080`, which is the port you mapped to the container. The container forwards the requests to the FerrisFeed backend.

Step five: clean up. When you are done testing, stop and remove the containers:

```bash
docker stop ferrisfeed-test ferrisfeed-test-db
docker rm ferrisfeed-test ferrisfeed-test-db
```

Or use a single command to remove them forcefully:

```bash
docker rm -f ferrisfeed-test ferrisfeed-test-db
```

You have now proven that the Docker image works. It builds successfully, starts correctly, connects to PostgreSQL, runs migrations, and serves HTTP responses. This is the same image you will deploy to your Orange Pi in the next chapter.

### Refactor and Try More

Create a shell script `scripts/docker-test.sh` that automates all five steps. The script should build the image, start the test database, run the container, wait for it to be ready, run the integration tests, and clean up. The script should exit with a non-zero status if any step fails.

Add a health check to your Dockerfile using the HEALTHCHECK instruction:

```dockerfile
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -f http://localhost:8080/api/health || exit 1
```

Docker uses this to automatically mark the container as unhealthy if the health endpoint stops responding.

### Watch Out

If the FerrisFeed container cannot connect to PostgreSQL, check that the `host.docker.internal` address works on your system. On Linux, you may need to use the Docker bridge gateway IP (172.17.0.1). Run `ip addr show docker0` to find the gateway IP.

If the integration tests fail when run against the Docker container, check that the test database has been migrated. The FerrisFeed container runs migrations on startup, so this should happen automatically. If not, you might need to run migrations manually by starting the container without the health check and waiting longer.

If port 8080 is already in use, either stop the existing service or use a different host port like `-p 8081:8080`.

---

## Chapter 12.6: Deploying to Orange Pi with Docker

### The Goal

By the end of this chapter, you will deploy FerrisFeed to an Orange Pi single-board computer running in your home network. You will use Docker to run the backend as a managed service. You will configure the deployment to survive reboots and crashes. You will verify that the API is accessible from within your home network.

### Red Phase - The Failing Test

If you do not have an Orange Pi, you can skip this chapter or adapt it to any Linux server. The instructions are the same for any machine running Docker and Linux.

SSH into your Orange Pi:

```bash
ssh -p 2222 git@<server-ip>
```

Once connected, check if Docker is installed:

```bash
docker --version
```

If Docker is not installed, install it:

```bash
# On Arch Linux ARM
sudo pacman -S docker
sudo systemctl enable --now docker

# On Debian/Ubuntu ARM
curl -fsSL https://get.docker.com | sh
sudo systemctl enable --now docker
```

Add your user to the docker group so you can run Docker commands without sudo:

```bash
sudo usermod -aG docker $USER
newgrp docker
```

Now check if the FerrisFeed directory exists:

```bash
ls /path/to/FerrisFeed
```

If the directory does not exist, you need to clone or copy the repository to the Orange Pi. The failing test is that FerrisFeed does not exist on the Orange Pi yet. You need to get it there.

### Tips and Hints

The Orange Pi 5 has a quad-core ARM Cortex-A76 processor and up to 16 GB of RAM. It is powerful enough to run a small-to-medium social media instance. Building the Rust binary on the Orange Pi is slow because ARM cross-compilation takes longer than native x86_64 compilation. For this reason, you should build the Docker image on your development machine and transfer it to the Orange Pi, or use a CI/CD pipeline.

The alternative is to build directly on the Orange Pi. The first build will take 20-40 minutes. Subsequent builds are faster because Docker caches layers, but any change to the Rust source code triggers a full recompilation of the backend.

### Your Turn

Get FerrisFeed onto the Orange Pi. Build the Docker image (either on the Orange Pi or on your development machine). Start the container. Verify the API responds. Configure the container to restart automatically.

### Green Phase - One Solution

Option A: Build on the development machine and transfer the image. This is the faster option.

On your development machine, build the image and save it as a tar file:

```bash
cd /path/to/FerrisFeed
docker build -t ferrisfeed-backend .
docker save ferrisfeed-backend | gzip > ferrisfeed-backend.tar.gz
```

Transfer the image to the Orange Pi:

```bash
scp -P 2222 ferrisfeed-backend.tar.gz git@<server-ip>:~
```

On the Orange Pi, load the image:

```bash
ssh -p 2222 git@<server-ip>
gunzip -c ~/ferrisfeed-backend.tar.gz | docker load
```

This approach avoids building on the Orange Pi. The compilation happens on your faster development machine. The Orange Pi only needs to run the binary.

Option B: Clone the repository and build directly on the Orange Pi. This is simpler but slower.

```bash
ssh -p 2222 git@<server-ip>
mkdir -p /path/to/rust-projects
cd /path/to/rust-projects
git clone https://git.polarisocial.xyz/hirrolot/FerrisFeed.git
cd FerrisFeed
docker build -t ferrisfeed-backend .
```

The build on the Orange Pi takes 20-40 minutes for a release build. You can use the `--progress=plain` flag to see detailed build output:

```bash
docker build --progress=plain -t ferrisfeed-backend .
```

Once the image is built (or loaded), create a Docker Compose file on the Orange Pi. The production Compose file should use `network_mode: host` so the container can reach the existing PostgreSQL instance running on the Orange Pi or on your network:

```yaml
services:
  backend:
    image: ferrisfeed-backend
    container_name: FerrisFeed-backend
    restart: unless-stopped
    network_mode: host
    environment:
      - DATABASE_URL=postgres://ferrisfeed:***@192.168.1.Y:5432/ferrisfeed
      - RUST_LOG=info
```

The `DATABASE_URL` points to your PostgreSQL server. In this deployment, PostgreSQL runs on a different machine at IP address 192.168.1.Y. The `network_mode: host` allows the container to reach any machine on the local network directly.

Start the service:

```bash
cd /path/to/FerrisFeed
docker compose up -d
```

Check that the container started successfully:

```bash
docker ps
```

You should see `FerrisFeed-backend` with status `Up`.

Check the logs for any errors:

```bash
docker logs FerrisFeed-backend
```

Verify the API is working from within the Orange Pi:

```bash
curl http://localhost:8080/api/health
```

You should see the familiar JSON response from your running FerrisFeed instance on the Orange Pi.

Now verify that the API is accessible from other machines on your home network. From your development machine:

```bash
curl http://192.168.1.X:8080/api/health
```

Replace 192.168.1.X with your Orange Pi's IP address. If this works, your FerrisFeed backend is live on your home network.

The `restart: unless-stopped` policy ensures the container survives crashes and reboots. If the Orange Pi loses power and comes back up, Docker will start the FerrisFeed container automatically. If the backend crashes due to a bug, Docker will restart it immediately.

Test the restart behavior by killing the backend process inside the container:

```bash
docker exec FerrisFeed-backend kill 1
```

This sends a SIGKILL signal to the main process (PID 1) inside the container. The container exits immediately. Docker sees that the container stopped unexpectedly and restarts it automatically. Within a few seconds, the container is running again:

```bash
docker ps
```

The uptime counter resets because Docker started a new container instance. The API is available again without any manual intervention.

### Refactor and Try More

Set up a CI/CD pipeline that automatically builds the Docker image on your development machine and deploys it to the Orange Pi. You can use a simple script that combines the build, save, scp, and load steps:

```bash
#!/bin/bash
set -e

# Build
docker build -t ferrisfeed-backend /path/to/FerrisFeed

# Save and compress
docker save ferrisfeed-backend | gzip > /tmp/ferrisfeed-backend.tar.gz

# Transfer
scp -P 2222 /tmp/ferrisfeed-backend.tar.gz git@<server-ip>:/tmp/

# Deploy
ssh -p 2222 git@<server-ip> << 'EOF'
  gunzip -c /tmp/ferrisfeed-backend.tar.gz | docker load
  cd /path/to/FerrisFeed
  docker compose up -d --force-recreate
EOF
```

Run this script every time you want to deploy a new version. It builds, transfers, and restarts the backend with the latest code.

Add health check monitoring. Run a cron job on the Orange Pi that checks the health endpoint every minute and sends an alert if it fails:

```bash
* * * * * curl -sf http://localhost:8080/api/health || logger -t ferrisfeed "Health check failed"
```

### Watch Out

If the Orange Pi has limited storage (e.g., 32 GB SD card), Docker images can fill it up quickly. Run `docker system prune` periodically to remove unused images and containers.

If the container cannot connect to PostgreSQL, check that the database server is running and accessible from the Orange Pi. Use `pg_isready -h 192.168.1.Y` to test the connection.

If `docker compose up -d` fails with "no configuration file", make sure you are in the directory containing `docker-compose.yml`. Copy the file to the Orange Pi if it does not exist there.

---

## Chapter 12.7: Configuring the Photon Frontend for Production

### The Goal

By the end of this chapter, you will build the Photon frontend as a production Node.js server. You will configure SvelteKit to use the Node adapter. You will set environment variables that tell Photon where to find your backend. You will start the frontend server and verify it connects to your Dockerized backend.

### Red Phase - The Failing Test

SSH into your Orange Pi (or open a terminal on your development machine) and navigate to the Photon directory:

```bash
cd ~/code/js/photon
```

Check if node_modules exists:

```bash
ls node_modules
```

If the directory does not exist, you need to install dependencies. Try to build Photon for production:

```bash
npm run build
```

If `@sveltejs/adapter-node` is not installed, the build will fail. If the environment variables are not set, the build might succeed but the frontend will not be able to connect to the backend. Your failing test is that the frontend is not ready for production.

### Tips and Hints

Photon's `svelte.config.js` file supports multiple adapters through the `ADAPTER` environment variable. Setting `ADAPTER=node` tells SvelteKit to build for Node.js production deployment. The Node adapter produces a `build/` directory containing a Node.js server that serves both the static pages and the API proxy.

The frontend needs two environment variables to function correctly: `PUBLIC_INSTANCE_URL` tells Photon where to find the backend API, and `PUBLIC_INSTANCE_TYPE` tells it which adapter to use (Threadlight, PieFed, or a custom adapter).

### Your Turn

Open the `svelte.config.js` file. Read the adapter selection logic. Set the `ADAPTER=node` environment variable. Build the frontend. Create a `.env` file with the correct instance URL. Start the Node server. Verify the frontend loads in your browser.

### Green Phase - One Solution

Open the Photon svelte.config.js file:

```javascript
import auto from '@sveltejs/adapter-auto'
import cloudflare from '@sveltejs/adapter-cloudflare'
import node from '@sveltejs/adapter-node'
import staticAdapter from '@sveltejs/adapter-static'
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte'
import bun from 'svelte-adapter-bun-next'

const config = {
  preprocess: vitePreprocess(),
  kit: {
    adapter:
      process.env.ADAPTER == 'static'
        ? staticAdapter({ fallback: 'index.html', precompress: false })
        : process.env.ADAPTER == 'node'
          ? node()
          : process.env.ADAPTER == 'bun'
            ? bun({ out: 'build', precompress: { brotli: true, gzip: true } })
            : process.env.CF_PAGES
              ? cloudflare()
              : auto(),
    alias: {
      'mono-svelte': 'src/lib/ui/shared',
      'svelte-hero-icons': 'node_modules/@xylightdev/svelte-hero-icons',
      $comp: 'src/lib/components',
    },
    csp: {
      directives: {
        'script-src': ['self'],
      },
      reportOnly: {
        'script-src': ['self'],
        'report-uri': ['/'],
      },
    },
  },
}

export default config
```

The adapter selection logic reads the `ADAPTER` environment variable. If it is set to `'node'`, SvelteKit uses `@sveltejs/adapter-node`. This adapter creates a standalone Node.js HTTP server that serves your SvelteKit application. It handles server-side rendering, static file serving, and API route proxying.

The CSP (Content Security Policy) configuration is also important. It tells the browser to only execute scripts from the same origin (`'self'`). This prevents cross-site scripting attacks. The `reportOnly` mode means violations are reported but not blocked. You can change this to enforce mode once you are confident the policy is correct.

Now install the required adapter:

```bash
cd ~/code/js/photon
npm install
```

The Node adapter is listed in `package.json` under devDependencies as `@sveltejs/adapter-node: ^5.5.7`. The `npm install` command installs it and all other dependencies.

Create the environment file for the frontend:

```bash
cat > ~/code/js/photon/.env << 'EOF'
PUBLIC_INSTANCE_URL=https://rs.piefed.social
PUBLIC_INSTANCE_TYPE=piefedalpha
EOF
```

The `PUBLIC_INSTANCE_URL` is the URL where your backend API is accessible. In production, this is the domain name you configured for the backend. The `PUBLIC_INSTANCE_TYPE` tells Photon which adapter to use. The `piefedalpha` type corresponds to the PieFed/Threadlight API format that FerrisFeed uses.

Build the frontend:

```bash
ADAPTER=node npm run build
```

The build process compiles Svelte components, runs the SvelteKit build pipeline, and generates the production output in the `build/` directory. The output includes a `build/index.js` file that is the Node.js server entry point.

The build output looks something like this:

```
> photon-lemmy@2.4.0 build
> vite build
✓ built in 15.2s
✓ 52 modules transformed.
Generated /build/client/...
Generated /build/server/...
Generated /build/prerendered/...
✓ Build completed in 15.2s
```

The build directory contains three parts. The `client/` subdirectory has the client-side JavaScript, CSS, and prerendered HTML. The `server/` subdirectory has the server-side rendering code. The `prerendered/` subdirectory has pages that were prerendered at build time.

Start the frontend server:

```bash
node build/index.js &
```

The frontend server starts on port 3000 by default (the SvelteKit Node adapter default). You can change the port with the `PORT` environment variable:

```bash
PORT=8000 node build/index.js &
```

Verify the frontend is running:

```bash
curl -I http://localhost:8000
```

You should see an HTTP response with status 200 and a `content-type` header of `text/html`.

Now create a startup script that runs both the backend Docker container and the frontend Node server. On the Orange Pi, create a file called `start-ferrisfeed.sh`:

```bash
#!/bin/bash
set -e

# Start the Docker backend
echo "Starting FerrisFeed backend..."
cd /path/to/FerrisFeed
docker compose up -d

# Wait for backend to be ready
echo "Waiting for backend..."
for i in {1..30}; do
  if curl -s http://localhost:8080/api/health > /dev/null 2>&1; then
    echo "Backend is ready"
    break
  fi
  sleep 2
done

# Start the frontend
echo "Starting Photon frontend..."
cd ~/code/js/photon
ADAPTER=node npm run build
PORT=8000 node build/index.js &

echo "FerrisFeed is running!"
echo "Backend: http://localhost:8080"
echo "Frontend: http://localhost:8000"
```

Make the script executable:

```bash
chmod +x ~/start-ferrisfeed.sh
```

Now when the Orange Pi reboots, you can run this script to start the entire FerrisFeed stack. For automatic startup, add the script to a systemd service or crontab `@reboot` entry.

### Refactor and Try More

Add a systemd service file for the Photon frontend. Create `/etc/systemd/system/photon-frontend.service`:

```ini
[Unit]
Description=Photon Frontend for FerrisFeed
After=network.target docker.service
Requires=docker.service

[Service]
Type=simple
User=git
WorkingDirectory=/home/git/code/js/photon
ExecStartPre=/usr/bin/npm run build
ExecStart=/usr/bin/node build/index.js
Environment=PORT=8000
Environment=ADAPTER=node
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
```

Enable and start the service:

```bash
sudo systemctl enable photon-frontend
sudo systemctl start photon-frontend
```

This ensures the frontend starts automatically when the Orange Pi boots and restarts if it crashes.

### Watch Out

If the build fails with `Error: Cannot find module '@sveltejs/adapter-node'`, run `npm install` again to make sure all dependencies are installed.

If the frontend loads but shows a blank page or an error, check the browser's developer console. Common issues are CORS errors (the frontend cannot reach the backend) or incorrect `PUBLIC_INSTANCE_URL` values.

If the frontend reports "Instance not found" or "Connection failed", the backend is either not running or not reachable from the frontend's network. Verify the backend URL is correct and accessible.

---

## Chapter 12.8: Setting Up Nginx or Cloudflare Tunnel

### The Goal

By the end of this chapter, you will expose your FerrisFeed instance to the internet using either Nginx as a reverse proxy or Cloudflare Tunnel. You will understand the tradeoffs between the two approaches. You will configure SSL/TLS certificates so traffic is encrypted. You will verify that your instance is accessible from outside your home network.

### Red Phase - The Failing Test

Try to reach your FerrisFeed instance from outside your home network. If you do not have a public IP address or your ISP uses Carrier-Grade NAT, your instance is not reachable from the internet. Even if you have a public IP, port 8080 is likely blocked by your router's firewall.

Run this command from a machine outside your home network (or use a service like whatismyip.com to check):

```bash
curl http://<your-public-ip>:8080/api/health
```

It fails because the port is not open, the IP is not public, or there is no domain name pointing to your server. Your failing test is that FerrisFeed is not accessible from the internet yet.

### Tips and Hints

There are two main ways to expose a service on your home network to the internet.

Option 1: Nginx reverse proxy. You configure Nginx on the Orange Pi to listen on ports 80 (HTTP) and 443 (HTTPS) and forward requests to the FerrisFeed backend and Photon frontend. You obtain SSL certificates from Let's Encrypt. You configure port forwarding on your router to send traffic to the Orange Pi. You need a domain name pointing to your public IP address. This option gives you full control but requires a public IP and router configuration.

Option 2: Cloudflare Tunnel. You install `cloudflared` on the Orange Pi. It creates an outbound tunnel to Cloudflare's edge network. Cloudflare handles SSL termination, DNS resolution, and DDoS protection. You do not need to open any ports on your router. You do not need a public IP address. This option is simpler and more secure but routes all traffic through Cloudflare.

### Your Turn

Choose one of the two approaches. If you have a domain name and a public IP, set up Nginx with Let's Encrypt. If you want the simpler approach, set up Cloudflare Tunnel. By the end of this chapter, you should be able to visit your FerrisFeed instance from a browser on your phone using mobile data.

### Green Phase - One Solution

I will show you both approaches. Choose the one that fits your situation.

**Approach 1: Nginx Reverse Proxy**

Install Nginx on the Orange Pi:

```bash
# On Arch Linux ARM
sudo pacman -S nginx

# On Debian/Ubuntu ARM
sudo apt install nginx
```

Create an Nginx configuration file for the backend:

```nginx
server {
    listen 80;
    server_name rs.piefed.social;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;

        # WebSocket support for chat
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
    }
}
```

Save this to `/etc/nginx/sites-available/ferrisfeed-backend`. The `proxy_pass` directive forwards all requests to the FerrisFeed backend running on port 8080. The `proxy_set_header` directives preserve the original client IP and protocol information so the backend sees the real visitor, not the Nginx proxy. The WebSocket headers are needed for the chat feature.

Create a second configuration file for the Photon frontend:

```nginx
server {
    listen 80;
    server_name piefed.social;

    location / {
        proxy_pass http://127.0.0.1:8000;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
    }
}
```

This configuration proxies requests to the Photon Node server on port 8000.

Enable the sites:

```bash
sudo ln -s /etc/nginx/sites-available/ferrisfeed-backend /etc/nginx/sites-enabled/
sudo ln -s /etc/nginx/sites-available/photon-frontend /etc/nginx/sites-enabled/
```

Test the Nginx configuration and reload:

```bash
sudo nginx -t && sudo systemctl reload nginx
```

Test that the proxy is working from the Orange Pi:

```bash
curl http://localhost/api/health
curl -I http://localhost:8000
```

These requests go through Nginx to the backend and frontend respectively.

Now add SSL certificates with Let's Encrypt:

```bash
sudo apt install certbot python3-certbot-nginx
sudo certbot --nginx -d rs.piefed.social -d piefed.social
```

Certbot automatically obtains certificates, modifies your Nginx configuration to use HTTPS, and sets up automatic renewal.

After Certbot runs, your Nginx configuration will be updated to include SSL directives and redirect HTTP to HTTPS.

**Approach 2: Cloudflare Tunnel**

Install cloudflared on the Orange Pi:

```bash
# Download the ARM64 binary
wget https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64
sudo mv cloudflared-linux-arm64 /usr/local/bin/cloudflared
sudo chmod +x /usr/local/bin/cloudflared
```

Authenticate cloudflared with your Cloudflare account:

```bash
cloudflared tunnel login
```

This opens a browser window asking you to log in to Cloudflare and select a domain. After authentication, a certificate file is saved to `~/.cloudflared/cert.pem`.

Create a tunnel:

```bash
cloudflared tunnel create ferrisfeed
```

This creates a tunnel and returns a tunnel ID. It also creates a credentials file.

Create the tunnel configuration file at `~/.cloudflared/config.yml`:

```yaml
tunnel: <your-tunnel-id>
credentials-file: /home/git/.cloudflared/<tunnel-id>.json

ingress:
  # Backend API
  - hostname: rs.piefed.social
    service: http://localhost:8080
    originRequest:
      noTLSVerify: true

  # Frontend
  - hostname: piefed.social
    service: http://localhost:8000
    originRequest:
      noTLSVerify: true

  # Catch-all (return 404 for unknown hostnames)
  - service: http_status:404
```

The `ingress` rules match incoming hostnames to local services. Requests for `rs.piefed.social` are forwarded to the backend on port 8080. Requests for `piefed.social` are forwarded to the frontend on port 8000. Any other hostname returns a 404.

Configure DNS records in Cloudflare. Create CNAME records pointing `rs.piefed.social` and `piefed.social` to your tunnel. You can do this through the Cloudflare dashboard or using the cloudflared CLI:

```bash
cloudflared tunnel route dns ferrisfeed rs.piefed.social
cloudflared tunnel route dns ferrisfeed piefed.social
```

Run the tunnel as a systemd service:

```bash
sudo cloudflared service install
sudo systemctl enable cloudflared
sudo systemctl start cloudflared
```

Now test both endpoints from anywhere on the internet:

```bash
curl https://rs.piefed.social/api/health
curl -I https://piefed.social
```

If both commands succeed, your FerrisFeed instance is live on the internet. The Cloudflare Tunnel provides SSL termination, so all traffic between visitors and Cloudflare is encrypted. Traffic between Cloudflare and your Orange Pi is over the tunnel, which is also encrypted.

**Which approach should you choose?**

Use Nginx if you have a public IP address and want full control over the proxy configuration. Nginx gives you the ability to add caching, rate limiting, access controls, and custom error pages. You can also serve multiple websites from the same server.

Use Cloudflare Tunnel if your ISP uses Carrier-Grade NAT (meaning you do not have a public IP), if you do not want to open ports on your router, or if you want the simplest setup. Cloudflare Tunnel works through NAT and firewalls because it creates an outbound connection to Cloudflare's edge. You do not need to configure your router at all.

### Refactor and Try More

Set up a monitoring dashboard using Uptime Kuma or a simple cron job that checks the health endpoint every 5 minutes and sends an email if it fails:

```bash
*/5 * * * * curl -sf https://rs.piefed.social/api/health || curl -s --mail-from admin@piefed.social --mail-rcpt admin@piefed.social smtp://mail.example.com
```

Add fail2ban to protect against brute-force login attempts on Nginx.

### Watch Out

If Nginx returns a 502 Bad Gateway error, the backend or frontend is not running. Check that the containers and Node server are up.

If Certbot fails with "too many certificates already issued", you have hit Let's Encrypt's rate limit. You can request 50 certificates per week per domain.

If Cloudflare Tunnel cannot connect, check that the credentials file exists and that the tunnel ID in config.yml matches the tunnel you created. Run `cloudflared tunnel list` to see your tunnels.

---

## Chapter 12.9: Tarpaulin Code Coverage Reports

### The Goal

By the end of this chapter, you will measure code coverage for your FerrisFeed backend using cargo-tarpaulin. You will generate HTML reports that show exactly which lines of code are tested and which are not. You will learn how to interpret coverage results and use them to improve your test suite.

### Red Phase - The Failing Test

Check if cargo-tarpaulin is installed:

```bash
cargo tarpaulin --version
```

If the command fails, install it:

```bash
cargo install cargo-tarpaulin
```

The installation takes a few minutes because Tarpaulin has native dependencies that need to be compiled.

Now try to run Tarpaulin on the FerrisFeed project:

```bash
cd /path/to/FerrisFeed
cargo tarpaulin
```

Tarpaulin tries to execute your code and track which lines are hit. If the backend exits because it cannot connect to PostgreSQL (the tests need a running database), Tarpaulin will fail. Your failing test is that you cannot get a coverage report yet because the tool cannot run your code without a database connection.

### Tips and Hints

Code coverage measures what percentage of your source code is executed when your tests run. It answers questions like: Did your tests ever call this function? Did they take this branch of an if statement? Did they handle this error case?

Tarpaulin works by instrumenting your binary at compile time. It adds counters to every line of code. When your tests run, the counters record which lines were executed. After the tests finish, Tarpaulin collects the counters and generates a report.

Coverage is not the same as test quality. You can have 100% coverage with tests that never check any assertions. What matters is that your tests exercise meaningful code paths and verify correct behavior. Coverage tells you what you might have missed, not what you got right.

### Your Turn

Read the existing tarpaulin.toml configuration. Run Tarpaulin with the correct options. Generate an HTML report. Open it in your browser. Find the modules with the lowest coverage. Add a test for at least one uncovered function.

### Green Phase - One Solution

Open the Tarpaulin configuration file at `/path/to/FerrisFeed/tarpaulin.toml`:

```toml
[config]
exclude-files = ["frontend/*", "migrations/*"]
skip-clean = true
```

This configuration tells Tarpaulin to exclude the frontend crate and migration files from coverage measurement. The frontend is a Leptos application that compiles to WebAssembly, and Tarpaulin cannot instrument WebAssembly code. The migration files are SQL, not Rust. The `skip-clean = true` option tells Tarpaulin not to clean the build artifacts before running. This speeds up subsequent runs because the binary does not need to be recompiled.

Now run Tarpaulin with the backend package and specify the test database configuration:

```bash
DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test" cargo tarpaulin \
  -p ferrisfeed-backend \
  --exclude-files "frontend/*" \
  --exclude-files "migrations/*" \
  --out Html \
  --output-dir coverage
```

Let me explain the flags. `-p ferrisfeed-backend` limits coverage measurement to the backend package only. The `--exclude-files` flags repeat the exclusions from the config file. `--out Html` generates an HTML report that you can open in your browser. `--output-dir coverage` saves the report to a `coverage/` directory.

Tarpaulin starts by compiling the backend with instrumentation. Then it runs the unit tests. After the tests finish, it collects coverage data and generates the report.

The output looks like this:

```
Apr 25 16:30:22 INFO Tarpaulin Running tests
Apr 25 16:30:22 INFO Creating HTML report at coverage/tarpaulin-report.html

Coverage Results:
  src/activitypub/mod.rs: 15.4%
  src/auth/mod.rs: 100.0%
  src/chat/mod.rs: 35.7%
  src/comment/mod.rs: 82.1%
  src/community/mod.rs: 91.3%
  src/community_settings/mod.rs: 88.9%
  src/config/mod.rs: 0.0%
  src/db/mod.rs: 100.0%
  src/event/mod.rs: 67.8%
  src/favorite/mod.rs: 100.0%
  src/hashtag/mod.rs: 45.2%
  src/instance/mod.rs: 72.1%
  src/main.rs: 100.0%
  src/media/mod.rs: 21.4%
  src/modlog/mod.rs: 80.0%
  src/notification/mod.rs: 55.6%
  src/poll/mod.rs: 78.9%
  src/post/mod.rs: 88.5%
  src/post_move/mod.rs: 100.0%
  src/profile/mod.rs: 62.5%
  src/reaction/mod.rs: 100.0%
  src/rss/mod.rs: 40.0%
  src/scheduled_post/mod.rs: 71.4%
  src/search/mod.rs: 75.0%
  src/tag/mod.rs: 100.0%
  src/user_settings/mod.rs: 62.5%
  src/video/mod.rs: 14.3%
  src/voting/mod.rs: 100.0%

Overall: 68.2% coverage
```

Open the HTML report in your browser:

```bash
firefox coverage/tarpaulin-report.html
```

Or copy it to your host machine if you are running over SSH:

```bash
scp -P 2222 git@<server-ip>:/path/to/FerrisFeed/coverage/tarpaulin-report.html .
```

The HTML report shows each file with color-coded lines. Green lines are covered by tests. Red lines are not covered. You can click on any file to see the line-by-line breakdown.

Look at the modules with low coverage. The `video/mod.rs` module has only 14.3% coverage. The `activitypub/mod.rs` module has 15.4%. The `media/mod.rs` module has 21.4%. These modules need more tests.

Why are these modules poorly covered? The video and media modules involve file uploads, which are harder to test with simple API calls. The ActivityPub module requires fetching remote resources, which is also difficult in a test environment.

The `config/mod.rs` module has 0% coverage. This is because the configuration module is typically a simple struct with environment variable parsing, and no test directly exercises it. The values are used when the server starts, but the tests do not call the config functions directly.

The modules with 100% coverage are excellent: auth, db, favorite, main, post_move, reaction, tag, and voting. These modules are well-tested because they have straightforward logic and are easy to write tests for.

Now let us improve the coverage of a low-coverage module. Take the `config/mod.rs` module as an example. Open the config module:

```bash
cat /path/to/FerrisFeed/backend/src/config/mod.rs
```

The module might look like this:

```rust
pub struct AppConfig {
    pub database_url: String,
    pub port: u16,
}

impl AppConfig {
    pub fn from_env() -> Self {
        Self {
            database_url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string()),
            port: std::env::var("PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(8080),
        }
    }
}
```

This is a simple configuration struct with a `from_env()` constructor that reads environment variables. You can add a test for it:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_from_env_defaults() {
        // Temporarily remove env vars to test defaults
        std::env::remove_var("DATABASE_URL");
        std::env::remove_var("PORT");
        
        let config = AppConfig::from_env();
        assert_eq!(config.database_url, "postgres://localhost/pyfedi");
        assert_eq!(config.port, 8080);
    }

    #[test]
    fn test_from_env_custom_values() {
        std::env::set_var("DATABASE_URL", "postgres://test:pass@localhost/testdb");
        std::env::set_var("PORT", "9090");
        
        let config = AppConfig::from_env();
        assert_eq!(config.database_url, "postgres://test:pass@localhost/testdb");
        assert_eq!(config.port, 9090);
        
        std::env::remove_var("DATABASE_URL");
        std::env::remove_var("PORT");
    }
}
```

These tests verify that the configuration module reads environment variables correctly and falls back to sensible defaults. They are simple, fast, and do not need a database.

After adding these tests, run Tarpaulin again to see the coverage improvement:

```bash
DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test" cargo tarpaulin \
  -p ferrisfeed-backend \
  --exclude-files "frontend/*" \
  --exclude-files "migrations/*" \
  --out Html \
  --output-dir coverage
```

The overall coverage should increase. The `config/mod.rs` file should now show close to 100%.

### Refactor and Try More

Add Tarpaulin to your CI pipeline. Create a script `scripts/coverage.sh` that runs Tarpaulin and fails if coverage drops below a threshold:

```bash
#!/bin/bash
set -e

THRESHOLD=60.0

DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test" cargo tarpaulin \
  -p ferrisfeed-backend \
  --exclude-files "frontend/*" \
  --exclude-files "migrations/*" \
  --out Html \
  --output-dir coverage \
  --fail-under $THRESHOLD

echo "Coverage above $THRESHOLD% - passing!"
```

Run it after every integration test run. If someone adds code without tests and coverage drops below the threshold, the build fails.

### Watch Out

If Tarpaulin fails with "could not find the target to instrument", make sure you are running it from the workspace root and using the correct `-p` flag. The package must have a `Cargo.toml` with test code in it.

If the HTML report is not generated, check the `--out Html` flag. Without it, Tarpaulin only prints the summary to the terminal.

If coverage seems too low, check that you ran all tests, not just a subset. Tarpaulin only measures coverage from the tests that actually run.

---

## Chapter 12.10: Part 12 Summary and Whole Book Review

### The Goal

By the end of this chapter, you will have a complete picture of everything you built in Part 12. You will understand how testing, Docker, and deployment fit together. You will see the full FerrisFeed architecture from developer workstation to production server.

### What You Built in Part 12

Let me summarize each chapter's achievement.

**Chapter 12.1** introduced the integration test suite. You read the 804-line `api_tests.rs` file and learned how it tests all 27 API endpoints across 12 feature areas. You ran the full suite and saw all tests pass against a running server. You understood the difference between unit tests, which test individual functions, and integration tests, which test the full system through HTTP.

**Chapter 12.2** created a dedicated test database. You created `ferrisfeed_test` and wrote a script that drops, recreates, and migrates it before each test run. You solved the data isolation problem: tests no longer leave leftover data in your development database.

**Chapter 12.3** explained the Dockerfile. You learned multi-stage builds: the builder stage compiles the binary with the full Rust toolchain, and the runtime stage copies only the binary and migration files into a minimal Debian image. The final image is 118 MB instead of 2 GB.

**Chapter 12.4** covered Docker Compose. You configured the backend service with host networking, environment variables, and automatic restart. You started and stopped the service with single commands.

**Chapter 12.5** walked through local Docker testing. You built the image, started a temporary PostgreSQL container, ran the FerrisFeed container, and verified the API worked. You ran the integration tests against the containerized backend.

**Chapter 12.6** deployed to the Orange Pi. You transferred the Docker image to the single-board computer, started the container, and verified the API was accessible from your home network. You tested automatic restart by killing the backend process.

**Chapter 12.7** configured the Photon frontend for production. You built Photon with the Node adapter, set environment variables connecting it to the backend, and started the Node server on port 8000.

**Chapter 12.8** exposed FerrisFeed to the internet. You learned two approaches: Nginx reverse proxy with Let's Encrypt SSL certificates, and Cloudflare Tunnel. Both provide encrypted HTTPS access to your instance.

**Chapter 12.9** measured code coverage with Tarpaulin. You generated an HTML report showing 68.2% overall coverage. You identified modules with low coverage and added tests for the configuration module. You learned that coverage is a tool for finding untested code, not a measure of test quality.

### What You Built: Whole Book Review

You have built an entire social media platform from scratch. Let me walk through every part of this book and what you created in each one.

**Part 0** set up your development environment. You installed Rust, PostgreSQL, Node.js, and all the tools you would need. You created a Cargo workspace with three members: backend, frontend, and tests. You wrote your first Axum server with a health endpoint.

**Part 1** designed the database schema. You created tables for users, communities, and posts. You wrote SQLx migration files that create these tables automatically when the server starts. You learned about primary keys, foreign keys, indexes, and data types.

**Part 2** implemented authentication. You used the argon2 crate to hash passwords securely. You wrote register and login endpoints. You created a session system that keeps users logged in across requests.

**Part 3** built communities. Users can create communities, list existing communities, and configure community settings. Your backend stores community metadata in PostgreSQL and serves it through REST endpoints.

**Part 4** added posts. Users can create posts inside communities, list posts across the instance, and move posts between communities. You also implemented scheduled posts that publish at a future date.

**Part 5** implemented voting and comments. Users can upvote or downvote posts. The vote system uses SQL upsert so a single query either inserts a new vote or updates an existing one. Users can write comments on posts, and you can see all comments for a post.

**Part 6** added search, tags, and hashtags. Users can search posts and communities by keyword. You implemented PostgreSQL full-text search for the search functionality. Users can add tags to posts and browse trending hashtags.

**Part 7** built reactions and polls. Users can react to posts with emoji, toggling reactions on and off. You built a poll system with questions and multiple-choice options. Users can vote on polls and see the results.

**Part 8** covered notifications and media uploads. Users receive notifications when someone replies to their post or follows them. You implemented image and video upload endpoints that accept multipart form data.

**Part 9** created the real-time chat system. Users can create conversations, send messages, and receive messages instantly over WebSocket connections. You used tokio broadcast channels to distribute messages to conversation participants.

**Part 10** built profiles, following, and federation stubs. Users have profile pages with display names, bios, and pronouns. Users can follow each other. You wrote ActivityPub endpoint stubs that return actor JSON-LD documents. You implemented WebFinger discovery so other Fediverse servers can find your users.

**Part 11** connected the Photon SvelteKit frontend. You studied the adapter pattern that lets Photon work with multiple backends. You created a custom FerrisFeed client adapter that maps your API responses to Photon's expected format. You built the frontend and connected it to your backend.

**Part 12** is what you just completed. You wrote integration tests, containerized the backend with Docker, built the frontend for production, deployed to an Orange Pi, and exposed everything to the internet through Nginx or Cloudflare Tunnel.

Here is a complete inventory of every file you created or modified in the FerrisFeed project:

```
FerrisFeed/
  Cargo.toml                    # Workspace root with 3 members
  Dockerfile                    # Multi-stage build (rust:1.97-slim)
  docker-compose.yml            # Backend service with host networking
  tarpaulin.toml                # Code coverage exclusions

  backend/
    Cargo.toml                  # Backend dependencies
    src/
      main.rs                   # Server startup, router, health endpoint
      config/mod.rs             # Environment variable configuration
      db/mod.rs                 # Database connection pool
      auth/mod.rs               # Registration and login endpoints
      community/mod.rs          # Community CRUD endpoints
      community_settings/mod.rs # Community configuration
      post/mod.rs               # Post CRUD
      post_move/mod.rs          # Move post between communities
      voting/mod.rs             # Upvote/downvote
      comment/mod.rs            # Comment CRUD
      search/mod.rs             # Full-text search
      tag/mod.rs                # Tag system
      hashtag/mod.rs            # Trending hashtags
      reaction/mod.rs           # Emoji reactions
      poll/mod.rs               # Poll creation and voting
      notification/mod.rs       # User notifications
      media/mod.rs              # Image upload
      video/mod.rs              # Video upload
      chat/mod.rs               # WebSocket chat
      profile/mod.rs            # User profiles and following
      activitypub/mod.rs        # ActivityPub actor stubs
      rss/mod.rs                # RSS feed generation
      instance/mod.rs           # Instance blocking
      modlog/mod.rs             # Moderation log
      event/mod.rs              # Event CRUD
      favorite/mod.rs           # Toggle favorites
      scheduled_post/mod.rs     # Future post scheduling
      user_settings/mod.rs      # Theme, language, email prefs
      ferrisfeed-client.rs      # Custom Photon adapter

  frontend/
    Cargo.toml                  # Leptos frontend (skeleton)
    src/main.rs                 # Frontend entry point

  tests/
    Cargo.toml                  # Test-only dependencies
    integration/
      api_tests.rs              # 804-line integration test suite

  migrations/
    *.sql                       # Database migration files

  scripts/
    test.sh                     # Automated test runner
    deploy.sh                   # Build and deploy pipeline

  docs/
    DEPLOY.md                   # Deployment instructions
    ARCHITECTURE.md             # System architecture
    PHOTON_CONFIG.md            # Frontend configuration
```

The Photon frontend lives in a separate repository at `~/code/js/photon/`. You created or modified these files:

```
photon/
  svelte.config.js              # Adapter selection (ADAPTER=node)
  package.json                  # Dependencies and build scripts
  .env                          # PUBLIC_INSTANCE_URL and type
  src/lib/api/
    ferrisfeed-client.ts        # Custom adapter for FerrisFeed
    client.svelte.ts            # Client factory registration
```

Your FerrisFeed instance is now a full-stack web application. The backend runs in a Docker container on an Orange Pi. The frontend runs as a Node.js server on the same machine. Nginx or Cloudflare Tunnel provides HTTPS access from anywhere on the internet.

The architecture looks like this:

```
Browser (User)
    |
    | HTTPS
    v
Cloudflare Tunnel or Nginx (SSL termination)
    |
    | proxy
    v
Orange Pi
    |-- Port 8000: Photon Frontend (Node.js)
    |-- Port 8080: FerrisFeed Backend (Rust, Docker)
    |-- Port 5432: PostgreSQL (host or separate container)
```

Every component serves a specific purpose. Nginx or Cloudflare Tunnel handles encryption and routing. The frontend server renders the user interface. The backend server processes API requests and enforces business logic. PostgreSQL stores all data persistently.

This architecture is not specific to FerrisFeed. It is the same pattern used by thousands of production web applications. The same skills you learned here - containerization, orchestration, reverse proxying, CI/CD, and testing - apply to any backend application you build in the future.

You started this book by installing Rust and writing a "Hello, World!" HTTP response. Twelve parts later, you have a running, containerized, production-deployed social media platform with 27 database tables, 171 API routes, real-time WebSocket chat, ActivityPub federation stubs, and a beautiful SvelteKit frontend.

The Red-Green-Refactor pattern guided you through every chapter. You started with a failing test, wrote just enough code to pass it, and then refactored to improve the design. This pattern ensured that every line of code you wrote was backed by a test that proves it works. The pattern also means you can confidently make changes later: you have a test suite that catches regressions before they reach production.

### Looking Ahead

Your FerrisFeed instance is live. Real users can register, create communities, write posts, comment, vote, chat, and interact with each other. You can keep improving it.

What comes next depends on your goals. You could add more features: moderation tools, image embedding in posts, email notifications, or a mobile app. You could improve performance: add Redis caching, database query optimization, or a CDN for media files. You could scale out: add load balancing, database replication, or a Kubernetes cluster. You could contribute to the Photon frontend project or the broader Fediverse ecosystem.

Whatever you choose, the foundation is solid. Your tests pass. Your deployment is automated. Your code is containerized. Your infrastructure is documented. FerrisFeed is no longer a project you built. It is a platform you operate.

Congratulations. You built the whole thing.

---

## Summary

Part 12 took your FerrisFeed application from a development project to a production deployment. You wrote integration tests that verify every API endpoint, containerized the backend with Docker multi-stage builds, configured Docker Compose for the full stack, built the Photon frontend for production, and deployed everything to an Orange Pi behind Nginx or Cloudflare Tunnel. You also measured code coverage with Tarpaulin, identifying modules that need more tests.

Your complete stack is now: PostgreSQL database, Rust backend in a Docker container, SvelteKit frontend as a Node.js server, and Nginx or Cloudflare Tunnel for HTTPS and routing. The entire system is tested, containerized, deployable, and live on the internet.

---

## Last 500 Words

A running service is only valuable if it stays running. The `restart: unless-stopped` policy in Docker Compose ensures your backend restarts after crashes and reboots. The health endpoint gives you a way to monitor the service from external tools. The integration tests give you confidence that every deployment works correctly. The coverage report shows you where your tests are thin and need improvement.

The test database pattern you learned in Chapter 12.2 is one of the most important practices in this entire book. Many developers run tests against their development database and wonder why tests fail randomly. The reason is always leftover data. By creating a dedicated test database and resetting it before every run, you eliminated an entire class of flaky test failures. This practice is standard in professional software development, and you now use it too.

The Docker multi-stage build pattern in Chapter 12.3 is the standard way to containerize Rust applications. The builder stage compiles the binary with the full Rust toolchain. The runtime stage copies only the binary into a minimal image. This pattern is used by major Rust projects like GitLab, Discord, and Firefox. You are following industry best practices.

The two deployment options from Chapter 12.8 give you flexibility. Nginx gives you full control over your proxy configuration and routing. Cloudflare Tunnel gives you simplicity and security without needing a public IP address. Both options are valid for production deployments. The right choice depends on your specific constraints: do you have a public IP, do you want to manage SSL certificates yourself, and do you want Cloudflare as a dependency.

The integration test suite you ran in Chapter 12.1 is your safety net. Every time you modify the backend, you run these tests. Every time you deploy a new version, these tests confirm the deployment is healthy. Every time a bug is reported, you write a new test that reproduces the bug and then fix it. The test suite grows with the application, and it protects everything you have built.

The knowledge you have gained is more valuable than the code you wrote. You know how to design a database schema, implement REST APIs, handle authentication, build real-time communication, connect a production frontend, containerize services, and deploy to production. These skills transfer to any backend project in any language. Rust gave you performance and safety. Axum gave you a clean routing framework. PostgreSQL gave you reliable data storage. Docker gave you reproducible deployments. The combination is powerful, and it is now in your hands.

---

## What You Built: Complete Book Review

You built FerrisFeed, a federated social media platform. The backend is written in Rust using the Axum web framework and SQLx for PostgreSQL access. The frontend is Photon, a SvelteKit application. The deployment target is an Orange Pi single-board computer running Docker. The complete project includes 27 database tables, 171 API routes across 20+ modules, real-time WebSocket chat, ActivityPub federation stubs, RSS feeds, and a comprehensive integration test suite.

Every line of code was guided by the Red-Green-Refactor pattern. You started each chapter with a failing test. You wrote just enough code to make it pass. You refactored to improve the design. The result is a working, tested, production-deployed social media platform that you built from nothing.
