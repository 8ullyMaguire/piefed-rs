# Part 2: Auth System

In this part, you will add user authentication to FerrisFeed. Users will register with a username, email, and password. They will log in by providing their username and password. Passwords will be protected using the argon2 hashing algorithm. The server will return a token that identifies who the user is.

You will write two password functions, two HTTP endpoints, and tests for everything. By the end of this part, your server will have real user registration and login.

---

## Chapter 2.1: How Password Hashing Works

### The Goal

By the end of this chapter, you will understand what password hashing is, why it matters, and how argon2 works. You will not write any code. You will learn the concepts you need before implementing password hashing in the next chapter.

### Red Phase - The Failing Test

Open your terminal and run this command:

```bash
grep -r "password" /path/to/FerrisFeed/backend/src/ --include="*.rs" | head -5
```

The output shows there are no password-related functions yet. If you look at the users table in the migration file, you will see a `password_hash` column. But nothing in the Rust code reads or writes that column yet. The failing test is that our code cannot store or verify passwords. We need to fix that.

### Tips and Hints

What happens if you store passwords in plain text? If someone steals your database, what do they get? How do websites check your password without storing it? What makes a hash different from encryption?

### Your Turn

Read this chapter. Do not write any code yet. When you finish, you will understand the tools you will use in the next chapter.

### Green Phase - One Solution

Password hashing is the solution to a specific problem. You need to check whether a user's password is correct, but you cannot store the actual password in the database. If someone steals the database, you do not want them to have a list of every user's password. Password hashing solves this by turning the password into a scrambled string that cannot be reversed.

Here is how it works. When a user registers, you take their password and run it through a hashing function. The hashing function produces a string of characters called the hash. You store the hash in the database. You throw away the original password. You never see it again.

When the user logs in later, they send their password again. You run the same hashing function on what they sent. You compare the result to the hash stored in the database. If they match, the password was correct. If they do not match, the password was wrong.

The key insight is that hashing is one-way. You cannot take a hash and figure out what password produced it. The only way to check a password is to hash the candidate and compare. This is why hashing is different from encryption. Encryption is two-way. You can encrypt something and decrypt it later. Hashing is one-way. Once you hash something, you cannot get the original back.

A hash function like SHA-256 is a general-purpose hash. It is fast. It produces the same output for the same input every time. But this speed is a problem for passwords. If SHA-256 is fast, an attacker can try billions of passwords per second. They can take a list of common passwords, hash each one, and compare the results to the hashes in your database. This is called a dictionary attack.

Password hashing functions solve this problem by being deliberately slow. They take extra time to compute, usually by running the hash thousands or millions of times in a loop. Making the hash slower means an attacker can try fewer passwords per second. A function that takes 100 milliseconds is fine for a user logging in. For an attacker trying 10 million passwords, 100 milliseconds per attempt would take over 11 days.

But slowing down the hash is not enough. There is another problem called a rainbow table attack. A rainbow table is a precomputed list of hashes for common passwords. If you use the same hash function on the same password, you get the same hash every time. An attacker can build a table that maps "password123" to its hash, then look for that hash in your database. If they find it, they know the user's password without computing anything.

The solution to rainbow tables is called salting. A salt is a random string of bytes that is unique for each user. When you hash a password, you combine the password with the salt before hashing. The salt is stored alongside the hash in the database. Even if two users have the same password, their hashes will be different because their salts are different. An attacker cannot build a rainbow table because they would need a separate table for every possible salt.

Here is the process step by step.

Registration:

1. User provides a password.
2. The system generates a random salt.
3. The system combines the password and salt.
4. The system hashes the combination.
5. The system stores the salt and hash together in the database.
6. The original password is discarded.

Login:

1. User provides a password.
2. The system looks up the user's stored hash and salt.
3. The system combines the provided password with the stored salt.
4. The system hashes the combination.
5. The system compares the result to the stored hash.
6. If they match, the password is correct.

Argon2 is the current gold standard for password hashing. It was the winner of the Password Hashing Competition in 2015. It has three variants. Argon2d uses data-dependent memory access and is resistant against GPU cracking attacks. Argon2i uses data-independent memory access and is resistant against side-channel attacks. Argon2id is a hybrid that starts with Argon2i and switches to Argon2d. It is the recommended variant for general use.

Argon2 has three configurable parameters. The memory cost controls how much RAM the hash uses. The default is 19456 KiB, which is about 19 MB. The time cost controls how many iterations the hash runs. The default is 2, meaning the hash function is run twice. The parallelism cost controls how many threads the hash can use. The default is 1, meaning it runs on a single thread. Increasing any of these makes the hash slower and harder to crack. A good rule of thumb is that the hash should take between 50 and 200 milliseconds on your server hardware. You can adjust the parameters to hit that target.

Let me explain why memory matters for password hashing. Regular hash functions like SHA-256 use very little memory. An attacker can run thousands of SHA-256 hashes simultaneously on a GPU because each hash only needs a small amount of memory. Argon2 defeats GPU attacks by requiring about 19 MB of memory per hash. A modern GPU has 8 GB of RAM, which means it can only run about 400 Argon2 hashes in parallel. A single hash using SHA-256 can run tens of thousands of times in parallel on the same GPU. This 50x reduction in parallelism makes Argon2 much harder to crack with GPU hardware.

The argon2 Rust crate wraps the C reference implementation. Version 0.5 provides the `Argon2` struct with a `hash_password` method and a `verify_password` method. It also provides a `SaltString` type that generates cryptographically random salts using the operating system's random number generator. The crate is maintained by the Rust cryptography community and is regularly updated to fix security issues.

Here is what the argon2 crate provides at a high level.

The `Argon2::default()` constructor creates an Argon2 instance with standard parameters. These parameters are safe for general use. They use Argon2id by default. The default parameters are documented in the crate and are chosen to provide good security on modern server hardware. If you are running on a very old or very slow machine, you may need to lower the memory cost. If you are running on a high-end server, you could increase it for extra security.

The `SaltString::generate(&mut OsRng)` function creates a new random salt. The `OsRng` type is from the `rand_core` crate. It reads randomness from the operating system, which on Linux reads from `/dev/urandom`. This is true randomness suitable for cryptographic use.

The `hash_password` method takes a password as bytes and a reference to the salt. It returns a `PasswordHash` that contains the hash, the salt, and the algorithm parameters all encoded in a single string. This is called the PHC string format. It looks like this:

```
$argon2id$v=19$m=19456,t=2,p=1$<base64-salt>$<base64-hash>
```

This string contains everything needed to verify the password later. It includes the algorithm name, the version, the memory and time parameters, the salt, and the hash. You store this entire string in the `password_hash` column. You do not store the salt separately because it is already in this string.

To verify a password, you parse this string back into a `PasswordHash` struct. Then you call `verify_password` with the password and the parsed hash. The `verify_password` method automatically extracts the salt and parameters from the hash string and uses them to verify the password. You do not need to pass the salt separately.

This design is important. Because the salt is stored inside the hash string, you cannot lose track of which salt belongs to which user. Everything is in one place. The PHC string format is a standard. If you change hashing libraries later, any library that supports the PHC format can verify existing hashes.

### Refactor and Try More

Read the argon2 crate documentation at docs.rs/argon2. Look at the `PasswordHash` struct documentation to understand all the fields in the PHC string format.

### Watch Out

Never write your own password hashing function. Cryptographic code is extremely hard to get right. The argon2 crate is written and reviewed by cryptography experts. Use it as-is.

Do not use MD5, SHA-1, or SHA-256 for password hashing. These are fast general-purpose hashes designed for checksums and digital signatures. An attacker can try billions of SHA-256 hashes per second on a modern GPU. Even a weak laptop can try millions per second.

Do not use bcrypt or scrypt if you can avoid it. Argon2 is newer and more secure. The Rust crate ecosystem supports argon2 well. Use it. The only reason to use bcrypt or scrypt today is if you are migrating from an existing system that uses them. For new projects, start with argon2.

Do not truncate or modify the hash string. The PHC string is self-contained. Store it exactly as produced by argon2. When you retrieve it, pass it directly to the verification function. If you modify the hash string in any way, verification will fail.

Think about the `password_hash` column size. The PHC string for argon2 with default parameters is about 120 characters long. The migration file defines the column as `VARCHAR(255)`, which is more than enough. If you increase the memory cost or time cost, the hash string gets longer. Make sure your column is wide enough to accommodate the longest hash your parameters produce.

Do not store the password in any log or error message. If your hashing function throws an error, log the error type but not the password value. The same applies to the registration and login handlers. Never print or log user passwords, even during debugging. Once a password is in a log file, it can be read by anyone with access to the logs.

---

## Chapter 2.2: Writing the hash_password Function

### The Goal

By the end of this chapter, you will write the `hash_password` function in `backend/src/auth.rs`. This function takes a plaintext password as input and returns a hashed password string using argon2. The function handles errors by returning a `Result` type.

### Red Phase - The Failing Test

Create the file `backend/src/auth.rs` with just the module declaration. Add this code:

```rust
use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
use argon2::Argon2;

fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    todo!()
}
```

Run this command:

```bash
cargo check -p ferrisfeed-backend 2>&1
```

The compiler will not complain about the `todo!()` yet because nothing calls this function. But the imports are correct. Now add this test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_password() {
        let password = "test_password_123";
        let hash = hash_password(password).unwrap();
        assert!(hash.starts_with("$argon2id$"));
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend test_hash_password -- --nocapture
```

The test will fail with a panic because `hash_password` calls `todo!()`. Your job is to replace the `todo!()` with real code.

### Tips and Hints

What does `SaltString::generate` need to create a random salt? What does `Argon2::default()` give you? What method on `Argon2` takes a password and a salt and returns a hash? What does `.to_string()` do to a `PasswordHash`?

### Your Turn

Open `backend/src/auth.rs`. Replace the `todo!()` in `hash_password` with actual code. Use the imports already at the top of the file. The function should generate a salt, create a default Argon2 instance, hash the password, and return the hash as a string. Run the test after each change until it passes.

### Green Phase - One Solution

Here is the completed `hash_password` function:

```rust
fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
    use argon2::Argon2;

    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2.hash_password(password.as_bytes(), &salt)?;
    Ok(hash.to_string())
}
```

Let me explain each line.

The `use` statements inside the function import the specific types we need. They are inside the function body instead of at the file level. This is a style choice. Keeping the imports scoped to the function makes it clear exactly what this function depends on. It also avoids cluttering the module-level namespace with types that are only used here. If another function in the same file needs `Argon2`, they can import it independently.

The first line of the function body is:

```rust
let salt = SaltString::generate(&mut OsRng);
```

`SaltString::generate` creates a new random salt. The `&mut OsRng` argument is a mutable reference to the operating system's random number generator. The `OsRng` type implements the `CryptoRngCore` trait, which is what `SaltString::generate` requires to produce cryptographically secure random bytes.

The salt is 16 bytes of random data, encoded as base64. Each call to `SaltString::generate` produces a different salt, even if called twice in the same millisecond. This is what makes rainbow table attacks impossible. Every user gets a unique salt, so every hash is unique.

The second line is:

```rust
let argon2 = Argon2::default();
```

`Argon2::default()` creates an Argon2 instance with the recommended default parameters. The defaults are:

- Algorithm: Argon2id (the hybrid variant)
- Version: 0x13 (the latest version)
- Memory cost: 19456 KiB (about 19 MB)
- Time cost: 2 iterations
- Parallelism: 1 thread

These defaults are safe for most applications. They provide a good balance between security and performance. The hash takes about 50 to 100 milliseconds on modern hardware, which is fast enough for a login endpoint but slow enough to make brute force attacks impractical.

The third line is:

```rust
let hash = argon2.hash_password(password.as_bytes(), &salt)?;
```

The `hash_password` method takes two arguments. The first is the password as a byte slice. The `.as_bytes()` call converts the `&str` to `&[u8]`. The second is a reference to the salt.

The method returns a `Result<PasswordHash, argon2::password_hash::Error>`. The `?` operator unwraps the Result. If hashing fails, the function returns early with the error. Hashing can fail if the password is empty, if the salt is invalid, or if the Argon2 parameters are out of range. In practice, with default parameters and a valid salt, hashing never fails.

The `PasswordHash` struct contains the algorithm identifier, version, parameters, salt, and hash value all parsed into separate fields. But we do not need the individual fields. We only need the string representation.

The fourth line is:

```rust
Ok(hash.to_string())
```

The `.to_string()` method converts the `PasswordHash` to its PHC string format. This is the complete hash string that you store in the database. It looks like:

```
$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$Z2VubG9uZ2hhc2h2YWx1ZQ
```

The `Ok()` wraps the string in a `Result::Ok` to match the function's return type of `Result<String, argon2::password_hash::Error>`.

Let me walk through the data flow one more time to make sure it is clear. The user sends a password as a string, like `"my_secret_pass"`. The `hash_password` function takes this as `&str`. It calls `.as_bytes()` to convert to raw bytes because Argon2 works on bytes, not on characters. Some characters in passwords might be multi-byte in UTF-8, so working on bytes ensures every possible password is handled correctly.

The `SaltString::generate` creates a random salt. This salt is different every time, even for the same password. The salt is 16 random bytes encoded as base64. The randomness comes from the operating system's cryptographic random number generator, which on Linux reads from `/dev/urandom`. This is the same source of randomness used for TLS keys and SSH keys.

The `Argon2::default()` creates the hasher with default parameters. The `hash_password` method takes the password bytes and the salt. It performs the following steps internally. First, it initializes internal state using the salt and password. Then it runs multiple passes over the memory buffer, each pass writing and reading from the buffer in a way that depends on both the password and the salt. The memory-hard nature of this process makes GPU-based cracking impractical. After the final pass, the resulting bytes are the hash value.

The `PasswordHash` struct formats all of this information into a PHC string. The string starts with a dollar sign, then the algorithm name (`argon2id`), then the version, then the parameters, then the salt, then the hash. Each section is separated by a dollar sign. The salt and hash are base64-encoded. The parameters section encodes the memory cost (`m=`), time cost (`t=`), and parallelism (`p=`) in a compact format.

The entire PHC string is about 120 characters long. This is what gets stored in the `password_hash` column of the `users` table. When the user logs in later, this same string is passed to `verify_password`, which parses it and extracts all the parameters needed to verify the password. The salt does not need to be stored separately because it is embedded in the PHC string.

### Refactor and Try More

Move the `use` statements from inside the function to the top of the file. This is the more common Rust style. Add a comment explaining that these imports are for argon2 password hashing.

### Watch Out

The `hash_password` method expects the password as `&[u8]`, not `&str`. Always call `.as_bytes()` to convert. Rust's type system will not let you pass a `&str` where `&[u8]` is expected. The compiler error tells you exactly what is wrong.

The `SaltString::generate` function requires a mutable reference to `OsRng`. The `&mut` is essential. If you forget it, the compiler says `OsRng` does not implement `CryptoRngCore`. This is because `generate` needs to update the RNG's internal state after producing random bytes.

The `?` operator only works inside a function that returns `Result`. The `hash_password` function returns `Result<String, argon2::password_hash::Error>`, so `?` works here. If you try to use `?` in a function that does not return a compatible Result type, the compiler gives an error about the `?` operator being used in a function that returns `()`.

---

## Chapter 2.3: Writing the verify_password Function

### The Goal

By the end of this chapter, you will write the `verify_password` function. This function takes a plaintext password and a stored hash string. It returns `true` if the password matches the hash and `false` if it does not.

### Red Phase - The Failing Test

Add this test to the `#[cfg(test)] mod tests` block in `backend/src/auth.rs`:

```rust
#[test]
fn test_verify_wrong_password() {
    let password = "test_password_123";
    let hash = hash_password(password).unwrap();
    assert!(!verify_password("wrong_password", &hash).unwrap());
}
```

Run the tests:

```bash
cargo test -p ferrisfeed-backend -- --nocapture
```

The test will fail to compile because there is no `verify_password` function yet. The compiler error says something like "cannot find function `verify_password` in this scope." Your job is to create this function.

### Tips and Hints

What type parses a PHC string back into a hash? What trait does `Argon2` implement for verification? What does `verify_password` return if the password matches? What does it return if the password does not match?

### Your Turn

Open `backend/src/auth.rs`. Add a `verify_password` function below `hash_password`. It should parse the hash string using `PasswordHash::new`, create a default `Argon2` instance, call `verify_password`, and return `Ok(true)` or `Ok(false)` based on the result. Run the test after each change.

### Green Phase - One Solution

Here is the completed `verify_password` function:

```rust
fn verify_password(password: &str, hash: &str) -> Result<bool, argon2::password_hash::Error> {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    use argon2::Argon2;

    let parsed_hash = PasswordHash::new(hash)?;
    Ok(Argon2::default().verify_password(password.as_bytes(), &parsed_hash).is_ok())
}
```

Let me explain each line.

The first line inside the function is:

```rust
let parsed_hash = PasswordHash::new(hash)?;
```

`PasswordHash::new` takes a string reference to a PHC-formatted hash string. It parses the string and extracts all the fields: the algorithm identifier, the version number, the memory and time parameters, the salt, and the hash value.

The `?` operator unwraps the Result. Parsing can fail if the string is not a valid PHC format. For example, if someone passes an empty string or a string that does not start with `$`, parsing returns an error. When that happens, the function returns early with the error.

The `PasswordHash` struct implements the `PasswordVerifier` trait when combined with the `Argon2` struct. This combination is what makes verification work. The parsed hash contains the salt and parameters that were used during hashing. The verifier extracts these and uses them to hash the candidate password the same way.

The second line is:

```rust
Ok(Argon2::default().verify_password(password.as_bytes(), &parsed_hash).is_ok())
```

Let me break this line down from the inside out.

`Argon2::default()` creates a new Argon2 instance with the same default parameters used during hashing. This is important because the parameters come from the parsed hash, not from the Argon2 instance. The Argon2 instance reads the parameters from the `PasswordHash` and uses those for verification. So even if you change the defaults later, old hashes are still verifiable.

`.verify_password(password.as_bytes(), &parsed_hash)` takes the candidate password as bytes and a reference to the parsed hash. It hashes the password using the salt and parameters from the parsed hash. Then it compares the result to the hash value stored in the parsed hash. If they match, it returns `Ok(())`. If they do not match, it returns `Err(VerifyError)`.

The `.is_ok()` method converts the Result to a bool. If `verify_password` returned `Ok`, then `.is_ok()` returns `true`. If it returned `Err`, `.is_ok()` returns `false`. This is how we get a boolean result from a function that returns a Result.

The `Ok()` wraps the bool in `Result::Ok` to match the function's return type of `Result<bool, argon2::password_hash::Error>`.

The function returns `Ok(true)` when the password matches the hash. It returns `Ok(false)` when the password does not match. It returns `Err(e)` only if parsing the hash string failed, which should never happen if you are using hashes that you generated yourself.

### Refactor and Try More

Write a test that calls `verify_password` with an invalid hash string like "not-a-hash". The test should assert that the result is an error, not a boolean.

### Watch Out

The `verify_password` method on `Argon2` takes the password first and the parsed hash second. The order matters. If you swap them, the compiler will notice because the types are different, but if you are using variables with reasonable names you will not make this mistake.

The argument to `PasswordHash::new` must be a `&str`. If you have a `String`, pass it as `&hash` or `hash.as_str()`. The compiler gives a clear error if the types do not match.

Verification returns a `Result<(), VerifyError>`. It does NOT return `Result<bool, ...>`. This is a common source of confusion when reading the argon2 documentation. A successful verification returns `Ok(())`. A failed verification returns `Err(VerifyError)`. You never get `Ok(false)`. This is why you need the `.is_ok()` call to convert to a boolean.

The `PasswordVerifier` trait must be in scope. The `use argon2::password_hash::PasswordVerifier` import at the top of the function brings the trait into scope. Without it, the `.verify_password` method is not available on `Argon2`.

---

## Chapter 2.4: Creating the Registration Endpoint

### The Goal

By the end of this chapter, you will create the `/api/auth/register` HTTP endpoint. Users will send their username, email, and password as JSON. The server will hash the password, insert the user into the database, and return the user's ID, username, and a token.

### Red Phase - The Failing Test

Make sure the server is running. In a separate terminal, start it:

```bash
cd /path/to/FerrisFeed
cargo run -p ferrisfeed-backend
```

Wait for the "Server running on" message. Now send a registration request using curl:

```bash
curl -s -X POST http://localhost:8080/api/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username":"testuser","email":"test@example.com","password":"mypassword123"}' | python3 -m json.tool
```

The server returns `404 Not Found` or a connection refused error. The route does not exist yet. We need to create it.

### Tips and Hints

What structs do you need to deserialize the request body and serialize the response? What Axum extractor reads a JSON body? What does the State extractor provide access to? How do you get a `PgPool` from Axum's state? What SQL query inserts a user and returns the new ID?

### Your Turn

Open `backend/src/auth.rs`. Add the `serde::Deserialize` and `serde::Serialize` imports at the top if they are not already there. The file already imports `axum::{extract::State, Json}` and `sqlx::PgPool`. You need `use serde::{Deserialize, Serialize};` for the struct derives.

Define the `RegisterRequest` struct with `username`, `email`, and `password` fields. All three are `pub String`. Derive `Debug` and `Deserialize` for the struct.

Define the `AuthResponse` struct with `user_id`, `username`, and `token` fields. All three are `pub String`. Derive `Debug` and `Serialize`.

Define the `UserRow` struct with `id` and `username` fields. Derive `Debug` and `sqlx::FromRow`.

Now write the `register` async handler function. It needs to:

1. Extract the database pool from Axum's state using `State(pool): State<PgPool>`.
2. Extract the request body using `Json(req): Json<RegisterRequest>`.
3. Call `hash_password` on the request password.
4. Insert the user into the database using `sqlx::query_as` with `INSERT ... RETURNING`.
5. Build a token string using `format!("token-{}", user.id)`.
6. Return the `AuthResponse` struct wrapped in `Json`.

After writing the handler, add the route to `main.rs`. Open `backend/src/main.rs` and find the `api_routes` Router. Add `.route("/auth/register", axum_post(auth::register))` to the chain.

Run `cargo check -p ferrisfeed-backend` to make sure everything compiles. Start the server with `cargo run -p ferrisfeed-backend`. Test the endpoint with the curl command shown above. If you get a 500 error, check the server terminal output for the error message. If you get a 409 error, the username or email already exists. Choose a different username.

### Green Phase - One Solution

First, add the structs at the top of `backend/src/auth.rs`, after the existing imports:

```rust
#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user_id: String,
    pub username: String,
    pub token: String,
}

#[derive(Debug, sqlx::FromRow)]
struct UserRow {
    id: String,
    username: String,
}
```

Let me explain each struct.

`RegisterRequest` has three fields: `username`, `email`, and `password`. The `Deserialize` derive macro tells Serde to create this struct from JSON. The field names match the JSON keys exactly in camelCase. If the request body has `{"username": "alice", "email": "alice@example.com", "password": "secret"}`, Serde maps each key to the corresponding field.

`AuthResponse` has three fields: `user_id`, `username`, and `token`. The `Serialize` derive macro tells Serde to convert this struct to JSON. When we return this from the handler, Axum will serialize it to JSON automatically.

`UserRow` has two fields: `id` and `username`. The `sqlx::FromRow` derive macro tells SQLx to create this struct from a database row. The field names must match the column names in the SQL query. The query uses `RETURNING id, username`, so the columns are `id` and `username`.

Now add a `LoginUserRow` struct that we will use in the next chapter:

```rust
#[derive(Debug, sqlx::FromRow)]
struct LoginUserRow {
    id: String,
    username: String,
    password_hash: String,
}
```

This struct has a `password_hash` field that `UserRow` does not. The login endpoint needs the hash to verify the password. The registration endpoint does not need the hash in the return value because it already has the plaintext password and just created the hash.

You may wonder why we use two separate structs instead of one struct with all four columns. The reason is that SQLx's `FromRow` derive maps struct fields to columns by name. If we used a struct with `id`, `username`, and `password_hash` for the registration query, the `password_hash` field would be populated even though we do not need it. This is not a bug, but it is wasteful. More importantly, if the registration query changes to not return `password_hash`, the code still compiles. With a shared struct, removing a column from the query would cause a compile error everywhere that struct is used. Separate structs give us flexibility to change each query independently.

Now here is the registration handler:

```rust
pub async fn register(
    State(pool): State<PgPool>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, (axum::http::StatusCode, String)> {
    let password_hash = hash_password(&req.password)
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let user = sqlx::query_as::<_, UserRow>(
        r#"
        INSERT INTO users (username, email, password_hash)
        VALUES ($1, $2, $3)
        RETURNING id, username
        "#
    )
    .bind(&req.username)
    .bind(&req.email)
    .bind(&password_hash)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;

    let token = format!("token-{}", user.id);

    Ok(Json(AuthResponse {
        user_id: user.id,
        username: user.username,
        token,
    }))
}
```

Let me explain each part of this function.

The function signature is:

```rust
pub async fn register(
    State(pool): State<PgPool>,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<AuthResponse>, (axum::http::StatusCode, String)>
```

The function is `pub` because `main.rs` needs to call it when setting up routes. It is `async` because it makes a database call inside. It takes two parameters.

`State(pool): State<PgPool>` is an Axum extractor. It extracts the application state, which is the `PgPool` that was passed to the router via `.with_state(pool)`. The `State(pool)` syntax uses Rust's destructuring to extract the pool directly into a variable called `pool`.

`Json(req): Json<RegisterRequest>` is another Axum extractor. It reads the request body and deserializes it as JSON into a `RegisterRequest` struct. If the JSON is malformed or missing required fields, Axum automatically returns a 400 Bad Request response before the handler even runs.

The return type is `Result<Json<AuthResponse>, (StatusCode, String)>`. The `Ok` variant contains the JSON response. The `Err` variant contains an HTTP status code and an error message string. Axum converts this tuple into an HTTP response automatically. A tuple of `(StatusCode, String)` becomes an HTTP response with that status code and body.

The first line of the function body is:

```rust
let password_hash = hash_password(&req.password)
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

This calls our `hash_password` function. The `.map_err` converts the argon2 error into an HTTP error. If hashing fails, the handler returns a 500 Internal Server Error with the error message. The `?` operator unwraps the Result. If the result is an Err, the function returns early with the converted error.

The database query uses `sqlx::query_as`. Here is the query:

```rust
let user = sqlx::query_as::<_, UserRow>(
    r#"
    INSERT INTO users (username, email, password_hash)
    VALUES ($1, $2, $3)
    RETURNING id, username
    "#
)
.bind(&req.username)
.bind(&req.email)
.bind(&password_hash)
.fetch_one(&pool)
.await
.map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;
```

The `sqlx::query_as::<_, UserRow>` function creates a query that maps each row to a `UserRow` struct. The `_` placeholder means SQLx infers the database type from the context.

The query uses raw SQL with `r#"..."#` syntax, which is Rust's raw string literal. The `r#` prefix means escape sequences inside the string are not processed. This is perfect for SQL because it avoids the need to escape quotes.

The SQL inserts a new row into the `users` table:

```sql
INSERT INTO users (username, email, password_hash)
VALUES ($1, $2, $3)
RETURNING id, username
```

The `$1`, `$2`, and `$3` are parameterized placeholders. SQLx replaces them with the bound values. Using parameterized queries instead of string formatting prevents SQL injection attacks. If someone tries to write `'-- DROP TABLE users;'` as their username, it will be treated as a literal string value, not as SQL code.

The `RETURNING id, username` clause is a PostgreSQL feature. After inserting the row, PostgreSQL returns the generated values. Since the `id` column uses `gen_random_uuid()::text` as its default, the generated ID is returned. Without `RETURNING`, we would have to query the database again to find the auto-generated ID.

The `.bind(&req.username)` call binds the first placeholder to the username. The `bind` method is type-safe. SQLx checks at compile time that the Rust type matches the PostgreSQL column type. If you try to bind a `String` to an `INTEGER` column, SQLx gives a compile error.

The `.fetch_one(&pool)` call executes the query and returns exactly one row. This is the right method for an INSERT with RETURNING because it always produces exactly one result. If the query returned zero rows (which should not happen for an INSERT), `.fetch_one` returns an error.

The `.await` keyword pauses the function until the database query completes. SQL queries over a network take time. The Tokio runtime can run other tasks while waiting for the database.

The `.map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?` converts the database error into an HTTP error. A `CONFLICT` status code (409) is used because the most likely error is a duplicate username or email, which violates the UNIQUE constraint on those columns. If someone tries to register with a username that already exists, the database returns a unique constraint violation error. The map_error converts this to a 409 response.

The next line is:

```rust
let token = format!("token-{}", user.id);
```

This creates a simple token string. The token format is `token-` followed by the user's ID. In a production application, you would generate a real session token here. For FerrisFeed, this simple format is enough for now. The token lets the client identify which user is making requests. When the client sends this token back, the server can look up the user by extracting the ID from the token string.

The final block is:

```rust
Ok(Json(AuthResponse {
    user_id: user.id,
    username: user.username,
    token,
}))
```

This constructs the response struct and returns it wrapped in `Json`. Axum serializes the struct to JSON and sets the Content-Type header to `application/json`.

Now add the route to `main.rs`. Find the `api_routes` Router and add this line:

```rust
.route("/auth/register", axum_post(auth::register))
```

The `axum_post` alias is defined earlier in `main.rs`:

```rust
use axum::{routing::{get, post as axum_post}, ...};
```

The `post as axum_post` import renames the standard `axum::routing::post` function to `axum_post`. This is because other modules might have their own `post` variable. The rename avoids naming conflicts.

Now run the curl command again:

```bash
curl -s -X POST http://localhost:8080/api/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username":"testuser","email":"test@example.com","password":"mypassword123"}' | python3 -m json.tool
```

You should see output like:

```json
{
    "user_id": "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
    "username": "testuser",
    "token": "token-a1b2c3d4-e5f6-7890-abcd-ef1234567890"
}
```

The `user_id` is a UUID generated by PostgreSQL. The `token` is the `token-` prefix followed by that UUID.

### Refactor and Try More

Add a check to the registration handler that validates the email format before hashing the password. If the email does not contain an `@` symbol, return a 400 Bad Request response. This way, invalid data is rejected before the expensive password hashing operation runs.

### Watch Out

The `sqlx::query_as` function uses a generic parameter for the row type. The syntax `sqlx::query_as::<_, UserRow>` uses `_` to infer the database type and `UserRow` as the Rust struct type. You can also write `sqlx::query_as::<UserRow, _>` in some versions. Check which syntax compiles for your version of SQLx.

The `r#"..."#` raw string syntax cannot contain `"#` in the string. If you ever need that sequence in your SQL, use `r##"..."##` instead. For normal SQL, the single `r#"..."#` is fine.

If you get a "column does not exist" error from PostgreSQL, check that the column name in your SQL matches the actual column name in the table. The users table has `password_hash`, not `password` or `password_hash`. The error message from PostgreSQL includes the column name, so it is easy to spot the mismatch.

If you get a "unique constraint violation" error, the username or email already exists in the database. The error message from PostgreSQL includes the specific constraint name, like `users_username_key` for the username unique constraint. You can use this information in the error response to tell the client whether it is the username or the email that is taken.

The `axum_post` alias in `main.rs` may look confusing at first. The `use axum::{routing::{get, post as axum_post}, ...};` line renames the `post` function to `axum_post`. This is necessary because some modules in the project also define a `post` variable. The alias prevents naming conflicts. If you forget the alias and write `post(auth::register)`, the compiler may complain about ambiguous names.

---

## Chapter 2.5: Creating the Login Endpoint

### The Goal

By the end of this chapter, you will create the `/api/auth/login` HTTP endpoint. Users will send their username and password as JSON. The server will look up the user, verify the password against the stored hash, and return the same response format as registration.

### Red Phase - The Failing Test

Make sure the server is running. Send a login request:

```bash
curl -s -X POST http://localhost:8080/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username":"testuser","password":"mypassword123"}' | python3 -m json.tool
```

The server returns `404 Not Found` because the route does not exist yet. We need to create it.

### Tips and Hints

What SQL query selects a user by username? What struct maps to the result of that query including the password hash? What happens if the user does not exist? What happens if the password is wrong? How do you return a 401 Unauthorized response?

### Your Turn

Open `backend/src/auth.rs`. Add the `LoginRequest` struct below the existing `RegisterRequest` struct. It should have `username` and `password` fields, both `pub String`. Derive `Debug` and `Deserialize`.

Now write the `login` async handler function. It should:

1. Extract the database pool from Axum's state.
2. Extract the login request body.
3. Query the database for a user with the matching username using `sqlx::query_as` with `SELECT ... WHERE username = $1`.
4. Use `.fetch_optional` to handle the case where no user exists.
5. Convert the `None` case to a 401 error using `.ok_or`.
6. Call `verify_password` to check the password against the stored hash.
7. If verification fails, return a 401 error.
8. If verification succeeds, return the same `AuthResponse` format as registration.

After writing the handler, add the route to `main.rs`:

```rust
.route("/auth/login", axum_post(auth::login))
```

Run `cargo check -p ferrisfeed-backend` to confirm compilation. Start the server and test with the curl commands shown above. Confirm that wrong passwords and non-existent users both return 401.

### Green Phase - One Solution

First, add the login request struct:

```rust
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}
```

This struct has only two fields. The login request does not need an email, only the username and password. The `Deserialize` derive lets Axum parse the JSON body into this struct.

Now here is the login handler:

```rust
pub async fn login(
    State(pool): State<PgPool>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, (axum::http::StatusCode, String)> {
    let user = sqlx::query_as::<_, LoginUserRow>(
        r#"
        SELECT id, username, password_hash
        FROM users
        WHERE username = $1
        "#
    )
    .bind(&req.username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid credentials".to_string()))?;

    let valid = verify_password(&req.password, &user.password_hash)
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if !valid {
        return Err((axum::http::StatusCode::UNAUTHORIZED, "Invalid credentials".to_string()));
    }

    let token = format!("token-{}", user.id);

    Ok(Json(AuthResponse {
        user_id: user.id,
        username: user.username,
        token,
    }))
}
```

Let me explain each part.

The function signature is similar to `register`:

```rust
pub async fn login(
    State(pool): State<PgPool>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, (axum::http::StatusCode, String)>
```

It takes the state and a JSON body, and returns the same response type as registration. This consistency is intentional. The frontend can handle the response format the same way whether the user just registered or just logged in.

The database query is:

```rust
let user = sqlx::query_as::<_, LoginUserRow>(
    r#"
    SELECT id, username, password_hash
    FROM users
    WHERE username = $1
    "#
)
.bind(&req.username)
.fetch_optional(&pool)
.await
.map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
.ok_or((axum::http::StatusCode::UNAUTHORIZED, "Invalid credentials".to_string()))?;
```

The query selects the `id`, `username`, and `password_hash` columns for the user with the matching username. The `LoginUserRow` struct has all three fields.

The key difference from `register` is `.fetch_optional` instead of `.fetch_one`. `fetch_optional` returns `Option<LoginUserRow>`. If a user with that username exists, the option contains the row. If no user exists, the option is `None`. The `.fetch_one` method would return an error if no rows matched, which is not what we want. We specifically need to handle the "user not found" case as an authentication failure.

The `.map_err` converts database errors to 500 Internal Server Error. A database error means something went wrong with the connection or the query itself, not that the credentials are wrong.

The `.ok_or` method converts the `Option` to a `Result`. If the option is `Some(user)`, it unwraps to the user value. If the option is `None`, it creates an `Err` with the provided error tuple. The tuple `(StatusCode::UNAUTHORIZED, "Invalid credentials".to_string())` tells Axum to return a 401 Unauthorized response with the body "Invalid credentials."

The next block is:

```rust
let valid = verify_password(&req.password, &user.password_hash)
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

if !valid {
    return Err((axum::http::StatusCode::UNAUTHORIZED, "Invalid credentials".to_string()));
}
```

This calls our `verify_password` function. The `.map_err` converts argon2 errors to 500 Internal Server Error. Hashing errors should not happen with normal inputs, but if they do, it is a server problem, not a client problem. The `?` unwraps the Result. If verification succeeds, `valid` is `true` or `false`. If verification fails due to an argon2 error (like an invalid hash format), the function returns a 500 error.

The `if !valid` check handles the case where the user exists but the password is wrong. The function returns early with a 401 Unauthorized response. The error message is the same whether the user does not exist or the password is wrong: "Invalid credentials." This is intentional. If you tell the user "username not found," an attacker can use that to discover which usernames are registered. Always return the same message for any authentication failure.

The final block is:

```rust
let token = format!("token-{}", user.id);

Ok(Json(AuthResponse {
    user_id: user.id,
    username: user.username,
    token,
}))
```

This is identical to the registration handler. The token format is the same. The response struct is the same. The client does not need to distinguish between registration and login responses beyond the HTTP method used.

Now add the route to `main.rs`:

```rust
.route("/auth/login", axum_post(auth::login))
```

Run the curl command again:

```bash
curl -s -X POST http://localhost:8080/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username":"testuser","password":"mypassword123"}' | python3 -m json.tool
```

You should see:

```json
{
    "user_id": "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
    "username": "testuser",
    "token": "token-a1b2c3d4-e5f6-7890-abcd-ef1234567890"
}
```

Now test with a wrong password:

```bash
curl -s -w "\nHTTP Status: %{http_code}\n" -X POST http://localhost:8080/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username":"testuser","password":"wrongpassword"}'
```

You should see HTTP Status: 401.

Test with a non-existent username:

```bash
curl -s -w "\nHTTP Status: %{http_code}\n" -X POST http://localhost:8080/api/auth/login \
  -H "Content-Type: application/json" \
  -d '{"username":"nobody","password":"anything"}'
```

You should also see HTTP Status: 401.

### Refactor and Try More

Add a rate limiter to the login endpoint. If a client tries to log in with wrong credentials more than 5 times in one minute, block further attempts for that IP address. This prevents brute force attacks.

Add a logout endpoint that clears the session. A POST to `/api/auth/logout` removes the session data from the store. The client calls this when the user clicks "Log Out" in the frontend.

Add email login as an alternative to username login. The login request could accept an `email` field in addition to `username`. If `username` is provided, look up by username. If `email` is provided, look up by email. This gives users the choice of how they want to log in.

### Watch Out

Always use `.fetch_optional` for lookups that might not find a match. Using `.fetch_one` would return an error that you would have to catch and convert to a 401. Using `.fetch_optional` with `.ok_or` is cleaner and more idiomatic.

The `.ok_or` method returns a `Result<T, E>`. The `?` operator unwraps the Result. If the result is `Err`, the function returns early. The types must match the function's error type. The error tuple `(StatusCode, String)` matches the error type in the function signature.

Do not reveal whether the username exists or the password was wrong. Always return "Invalid credentials" for both cases. An attacker who can distinguish between "user not found" and "wrong password" can enumerate valid usernames.

---

## Chapter 2.6: Adding Session Management with tower-sessions

### The Goal

By the end of this chapter, you will understand how session management works in FerrisFeed. The server uses `tower-sessions` to manage HTTP sessions. Sessions are stored in memory and expire after 24 hours of inactivity. You will add the session middleware to the server and configure it properly.

### Red Phase - The Failing Test

Run the server and check whether session cookies are being set:

```bash
curl -s -v -X POST http://localhost:8080/api/auth/register \
  -H "Content-Type: application/json" \
  -d '{"username":"sessionuser","email":"session@example.com","password":"mypassword123"}' 2>&1 | grep -i "set-cookie"
```

If the session middleware is not configured, there is no `Set-Cookie` header in the response. The failing test is that sessions do not exist yet. (In the actual FerrisFeed code, sessions ARE configured in main.rs, but for this chapter we will show how that configuration works.)

### Tips and Hints

What is the `MemoryStore` in tower-sessions? What does `SessionManagerLayer` do? How does the session layer integrate with Axum's middleware stack? What is the `Expiry::OnInactivity` policy? Why set `with_secure(false)` during development?

### Your Turn

Open `backend/src/main.rs`. Find the session configuration section. It should be near the top of the `main` function, after the pool creation and before the router setup. Add the session store and middleware layer if they are not there.

### Green Phase - One Solution

Here is the session configuration from `backend/src/main.rs`:

```rust
let session_store = MemoryStore::default();
let session_layer = SessionManagerLayer::new(session_store)
    .with_secure(false)
    .with_expiry(Expiry::OnInactivity(time::Duration::hours(24)));
```

The session middleware must also be added to the router. In the router construction:

```rust
let app = Router::new()
    .route("/", get(hello))
    .nest("/api", api_routes)
    .nest("/api/chat", chat_routes)
    .merge(ap_routes)
    .merge(rss_routes)
    .layer(cors)
    .layer(session_layer);
```

Let me explain each part.

The first line creates a new memory store:

```rust
let session_store = MemoryStore::default();
```

`MemoryStore` is a session storage backend that keeps session data in RAM. It is provided by the `tower-sessions` crate. The `default()` constructor creates an empty store with no sessions. As users register and log in, their session data is stored in a `HashMap` keyed by session ID.

Memory store has one big advantage and one big disadvantage. The advantage is that it is simple. There is no database to configure, no files to manage. The session data lives in the server process's memory. The disadvantage is that sessions are lost when the server restarts. If you stop and restart the server, all active sessions are gone. Users have to log in again.

For development, this is fine. For production, you would use a persistent store like a PostgreSQL-backed session store, which tower-sessions also supports.

The second line creates the session middleware layer:

```rust
let session_layer = SessionManagerLayer::new(session_store)
    .with_secure(false)
    .with_expiry(Expiry::OnInactivity(time::Duration::hours(24)));
```

`SessionManagerLayer` is a Tower middleware layer that manages HTTP sessions. It intercepts every request and attaches a session object to the request extensions. The session object is available to any handler that extracts it using `Session` from `tower-sessions`.

The `.with_secure(false)` method disables the Secure flag on the session cookie. In production, you would set this to `true` to ensure cookies are only sent over HTTPS. During development, the server runs over plain HTTP, so the Secure flag would prevent the browser from sending the cookie.

The `.with_expiry(Expiry::OnInactivity(time::Duration::hours(24)))` method sets the session expiry policy. `Expiry::OnInactivity` means the session expires after 24 hours of inactivity. If the user makes a request within that window, the expiry timer resets. If the user goes away for 24 hours and comes back, their session has expired and they need to log in again.

Tower-sessions uses a cookie to track sessions. When a user makes their first request, the session middleware creates a new session and sends a `Set-Cookie` header in the response. The cookie contains the session ID. On subsequent requests, the browser sends the cookie back, and the middleware looks up the session data in the store.

The session middleware is added to the router using `.layer(session_layer)`:

```rust
let app = Router::new()
    .route("/", get(hello))
    .nest("/api", api_routes)
    .nest("/api/chat", chat_routes)
    .merge(ap_routes)
    .merge(rss_routes)
    .layer(cors)
    .layer(session_layer);
```

The order of layers matters in Tower. The `.layer(session_layer)` call wraps the entire router with session middleware. Every request that comes to the server passes through the session middleware before reaching any route handler. The session middleware checks the request for a session cookie, loads the session data from the store, and makes it available to handlers.

The `cors` layer is added before the session layer. This means CORS headers are set before session handling. In Tower, layers are applied from the bottom up, or from the inside out. The first `.layer()` call becomes the outermost layer. The last `.layer()` call becomes the innermost layer, closest to the handlers.

Let me explain how session cookies work in more detail. When a user makes their first request to the server, the session middleware does not find a session cookie in the request headers. It creates a new session ID, generates a new `Session` object, and stores it in the `MemoryStore`. The session ID is sent back to the client as a `Set-Cookie` HTTP header. The browser stores this cookie and sends it back with every subsequent request.

The cookie name is `id` by default in tower-sessions. The cookie value is the session ID, which is a random string generated by the server. The cookie also has attributes that control when and how the browser sends it back. The `Secure` attribute (disabled with `.with_secure(false)`) tells the browser to only send the cookie over HTTPS. The `HttpOnly` attribute tells the browser that JavaScript cannot read the cookie, which prevents cross-site scripting attacks from stealing the session. The `SameSite` attribute controls whether the cookie is sent with cross-site requests. Tower-sessions sets `HttpOnly` and `SameSite` by default.

The `Expiry::OnInactivity` policy means the session expires after 24 hours of no activity. Every time the user makes a request, the session's last-access time is updated. If 24 hours pass without any request, the session expires. The `SessionManagerLayer` checks the expiry on every request. If the session has expired, it is removed from the store, and a new session is created.

The alternative to `OnInactivity` is `Expiry::AtTime(..)`, which sets a fixed expiry time regardless of activity. For example, you could set all sessions to expire at midnight. The `OnInactivity` policy is more common for web applications because it keeps active users logged in while logging out inactive ones.

The `MemoryStore` is a simple `HashMap` behind a `RwLock`. When a session is created, the store inserts the session data with the session ID as the key. When a request arrives with a session cookie, the store looks up the session by ID. The store is shared across all threads using an `Arc`, which is why it uses a `RwLock` instead of a `Mutex` for concurrent access.

### Refactor and Try More

Replace `MemoryStore` with `PostgresStore` from `tower-sessions-sqlx`. This stores sessions in the database so they survive server restarts. You will need to add the `tower-sessions-sqlx` crate to Cargo.toml and create a session table in your migration.

Add a check in the registration handler that stores the user ID in the session after registration. Then add a `/api/auth/me` endpoint that returns the current user's information by reading the session. This pattern is useful for frontend applications that need to check whether a user is logged in on page load.

Try setting different expiry policies. Change `Expiry::OnInactivity` to `Expiry::AtTime(chrono::Utc::now() + chrono::Duration::hours(1))` to see how fixed expiry works differently. What happens when you log in, wait an hour, and try to access a protected endpoint?

### Watch Out

The `with_secure(false)` call is only for development. If you deploy to production without HTTPS and set `with_secure(true)`, browsers will not send the session cookie. The session middleware never sees the cookie, so it creates a new session on every request. The user is never authenticated even though they logged in successfully.

Memory store sessions do not survive server restarts. If you are debugging a session issue, remember that restarting the server clears all sessions. You will see a `Set-Cookie` header in the response, but the new session has no data because you just restarted.

The `time::Duration::hours(24)` function is from the `time` crate, which is a dependency of `tower-sessions`. You do not need to add `time` to your Cargo.toml separately if you already have `tower-sessions`. It is pulled in as a transitive dependency. The `time` crate is different from `std::time::Duration` in Rust's standard library. Tower-sessions uses the `time` crate for its Duration type because it supports more operations like `hours()`, `days()`, and `minutes()`. The standard library's `Duration` uses `from_secs()` instead.

Session cookies are sent with every request to the server, including requests for static files, API endpoints, and image assets. This adds about 200 bytes to each request header. For a low-traffic server like FerrisFeed in development, this is negligible. For a high-traffic production server, you might want to serve static assets from a different domain to avoid sending cookies with every image request.

The session layer must be added to the outermost Router, not to individual sub-routers. In the FerrisFeed code, the session layer is applied to the top-level `app` router after nesting all the sub-routers. If you applied the session layer to only the `api_routes` sub-router, requests to the root `/` endpoint would not have session support. The `layer` method wraps the entire router it is called on.

---

## Chapter 2.7: Writing Unit Tests for Password Hashing

### The Goal

By the end of this chapter, you will write unit tests that verify the `hash_password` and `verify_password` functions work correctly. These tests run in-process and do not need a database or a running server. They test the core logic of password hashing in isolation.

### Red Phase - The Failing Test

Run the existing tests:

```bash
cargo test -p ferrisfeed-backend -- --nocapture
```

The `test_hash_password` and `test_verify_wrong_password` tests should be in `backend/src/auth.rs` inside the `#[cfg(test)] mod tests` block. If they are missing, add them. If they already exist from earlier chapters, run them to make sure they pass.

Now add a new test that reveals a potential issue:

```rust
#[test]
fn test_hash_is_different_each_time() {
    let password = "same_password";
    let hash1 = hash_password(password).unwrap();
    let hash2 = hash_password(password).unwrap();
    assert_ne!(hash1, hash2, "Each hash should use a unique salt");
}
```

Run the tests. This test should pass because each call to `hash_password` uses a different random salt, so the hashes are different. If this test fails, it means the salt is not being randomized.

### Tips and Hints

How do you assert that two values are not equal? What does `assert!` take as an argument? How do you write a test that checks `verify_password` returns `Ok(false)` for a wrong password? How do you test that an empty password is handled correctly?

### Your Turn

Add the `test_hash_is_different_each_time` test to the test module. Also add tests for empty passwords and very long passwords. Run `cargo test -p ferrisfeed-backend` and ensure all tests pass.

### Green Phase - One Solution

Here is the complete test module with the two original tests and the new one:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_password() {
        let password = "test_password_123";
        let hash = hash_password(password).unwrap();
        assert!(hash.starts_with("$argon2id$"));
    }

    #[test]
    fn test_verify_wrong_password() {
        let password = "test_password_123";
        let hash = hash_password(password).unwrap();
        assert!(!verify_password("wrong_password", &hash).unwrap());
    }

    #[test]
    fn test_hash_is_different_each_time() {
        let password = "same_password";
        let hash1 = hash_password(password).unwrap();
        let hash2 = hash_password(password).unwrap();
        assert_ne!(hash1, hash2, "Each hash should use a unique salt");
    }
}
```

Let me explain each test.

The `test_hash_password` test verifies the basic happy path. It hashes a password and checks that the result starts with `$argon2id$`. This prefix identifies the algorithm as Argon2id in PHC string format. If the hash starts with this prefix, it means the algorithm is correct and the output is in the expected format.

This test does not verify that the hash is valid or that verification will work. It only checks the format. The next test handles that verification.

The `test_verify_wrong_password` test verifies that verification correctly rejects wrong passwords. It hashes a known password, then tries to verify a different password. The `!` operator negates the boolean result. The test passes if `verify_password` returns `false` for the wrong password.

This test also implicitly verifies that `hash_password` works. If `hash_password` produced an invalid hash, `verify_password` would return an error or panic, and the test would fail. So this single test covers both functions.

The `test_hash_is_different_each_time` test verifies that each call to `hash_password` produces a unique hash, even for the same password. The `assert_ne!` macro asserts that its two arguments are not equal. The optional third argument is a custom error message.

This test is important because it confirms that salt generation is working. If the salt were not random, two hashes of the same password would be identical. An attacker could build a rainbow table for the fixed salt and crack all passwords at once.

Let me verify what happens when you run these tests:

```bash
$ cargo test -p ferrisfeed-backend -- --nocapture

running 3 tests
test tests::test_hash_password ... ok
test tests::test_hash_is_different_each_time ... ok
test tests::test_verify_wrong_password ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The `#[cfg(test)]` attribute on the module is important. It tells the Rust compiler to only compile this module when running tests. When you build the release binary with `cargo build --release`, the entire test module is excluded. No test code ends up in the production binary.

The `use super::*;` import brings all the functions from the parent module (auth.rs) into scope for the test module. This is why the tests can call `hash_password` and `verify_password` without any additional imports.

### Refactor and Try More

Add a test for empty passwords:

```rust
#[test]
fn test_hash_empty_password() {
    let password = "";
    let result = hash_password(password);
    assert!(result.is_ok(), "Empty password should still hash successfully");
    let hash = result.unwrap();
    assert!(hash.starts_with("$argon2id$"));
}
```

Argon2 can hash empty passwords because it works on arbitrary byte sequences. The test confirms this by trying to hash an empty string and checking the format of the result.

Add a test for very long passwords (10,000 characters). Argon2 has a maximum password length. The test should verify that an overly long password produces an error:

```rust
#[test]
fn test_hash_very_long_password() {
    let password = "a".repeat(10_000);
    let result = hash_password(&password);
    // Argon2 may accept this or return an error depending on the configuration
    // The important thing is that it does not panic
    if let Err(e) = result {
        assert!(e.to_string().contains("password"), "Error should mention password");
    }
}
```

### Watch Out

Unit tests in the `#[cfg(test)] mod tests` block run with `cargo test -p ferrisfeed-backend`. They do NOT run with `cargo test -p ferrisfeed-tests` because that targets the integration test workspace member. If your tests seem to disappear, check which package you are testing.

The `assert_ne!` macro requires the values to implement the `PartialEq` trait. Strings implement `PartialEq`, so comparing two hashes works fine.

Tests run in parallel by default. If you have tests that share a resource (like a database), they can interfere with each other. The unit tests in this chapter do not share any resources, so parallelism is safe. Rust's test runner spawns one thread per test by default. For the three hash tests, three threads run simultaneously. Because each test hashes a different password and does not modify any shared state, there is no risk of interference.

The `#[cfg(test)]` attribute is a conditional compilation flag. It tells the compiler to include the annotated item only when the `test` configuration option is active. This configuration is set automatically when you run `cargo test`. It is not set when you run `cargo build` or `cargo check`. This means the test module and all its contents are completely absent from the compiled binary in release builds. There is no runtime overhead from test code in production.

One common mistake is to put test-only code outside the `#[cfg(test)]` module. For example, if you write a helper function used only by tests, it should be inside the test module or annotated with `#[cfg(test)]` itself. Otherwise, the compiler includes it in the release binary, wasting space. In `auth.rs`, the `UserRow` and `LoginUserRow` structs are not behind `#[cfg(test)]` because they are used by the actual handlers. The hash functions are also not behind `#[cfg(test)]` because the handlers call them.

The test module uses `use super::*;` to import everything from the parent module. This includes the hash functions, the error type, and everything else defined at the module level. It does NOT import items from sibling modules or external crates. If a test needs `argon2::password_hash::Error`, it must import it separately or use the full path. The `super::*` import only covers the current module's parent scope.

---

## Chapter 2.8: Writing Integration Tests for Auth

### The Goal

By the end of this chapter, you will write integration tests for the registration and login endpoints. These tests send real HTTP requests to the running server and verify the responses. They test the full stack: HTTP handler, password hashing, database queries, and response serialization.

### Red Phase - The Failing Test

Make sure the server is running. Run the integration tests:

```bash
cargo test -p ferrisfeed-tests -- --nocapture
```

The tests may fail because they expect certain usernames to be available, and previous test runs may have left data in the database. Or they may pass if the database was cleaned. Either way, we need to add auth-specific integration tests to the test suite.

Open `tests/integration/api_tests.rs` and look for the auth section. Add these tests:

```rust
#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "testuser_1",
            "email": "test1@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["user_id"].is_string());
    assert_eq!(body["username"], "testuser_1");
    assert!(body["token"].is_string());
}
```

Run the specific test:

```bash
cargo test -p ferrisfeed-tests test_register_user -- --nocapture
```

This test will fail if the server is not running, if the database is not accessible, or if the username `testuser_1` already exists from a previous run. Let us examine each failure case to understand what we need to fix.

### Tips and Hints

What HTTP method does the registration endpoint use? What Content-Type header does the request need? How do you send JSON with reqwest? How do you parse the JSON response? What fields should the response contain?

### Your Turn

Make sure the server is running. Drop and recreate the test data if needed. Run the `test_register_user` test. Fix any issues. Then add the `test_login_user` and `test_login_wrong_password` tests. Run all three and make sure they pass.

### Green Phase - One Solution

Here are the complete integration tests for auth:

```rust
#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "testuser_1",
            "email": "test1@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["user_id"].is_string());
    assert_eq!(body["username"], "testuser_1");
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_user() {
    let client = reqwest::Client::new();

    // Register first
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "loginuser_1",
            "email": "login1@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("register failed");

    // Login
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({
            "username": "loginuser_1",
            "password": "securepassword123"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], "loginuser_1");
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_wrong_password() {
    let client = reqwest::Client::new();

    // Register
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "wrongpwuser",
            "email": "wrongpw@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("register failed");

    // Login with wrong password
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({
            "username": "wrongpwuser",
            "password": "wrongpassword"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 401);
}
```

Let me explain each test.

The `test_register_user` test sends a POST request to the registration endpoint with a JSON body containing `username`, `email`, and `password`. It asserts that:

- The response status is 200 OK.
- The `user_id` field in the response is a JSON string.
- The `username` field matches what we sent.
- The `token` field is a JSON string.

The `test_login_user` test is more complex. It first registers a user by sending a POST to the registration endpoint. It ignores the response from registration because we only need the user to exist in the database. Then it sends a POST to the login endpoint with the same username and password. It asserts that:

- The response status is 200 OK.
- The `username` field matches what we sent.
- The `token` field is a JSON string.

The `test_login_wrong_password` test also registers a user first. Then it sends a login request with the correct username but a wrong password. It asserts that:

- The response status is 401 Unauthorized.
- It does not check the response body because the body is just a string message.

The `expect("request failed")` calls are important. If the server is not running, reqwest will return an error because it cannot connect. The `expect` call converts that error into a panic with a clear message. Without it, the error would be hard to diagnose. When the test fails with "request failed: error sending request for url ...", you know immediately that the server is not running.

Each test uses a unique username. The tests use `testuser_1`, `loginuser_1`, and `wrongpwuser`. Using unique names prevents collisions when tests run in parallel or when you run the tests multiple times against the same database. If two tests try to register the same username, the second one gets a 409 Conflict error and fails.

Now run all the auth tests:

```bash
cargo test -p ferrisfeed-tests test_register_user test_login_user test_login_wrong_password -- --nocapture
```

You should see:

```
running 3 tests
test test_login_wrong_password ... ok
test test_register_user ... ok
test test_login_user ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

### Refactor and Try More

Add a test that registers the same user twice and asserts the second attempt returns 409 Conflict. This tests that the UNIQUE constraint on the username column is working correctly.

Add a test that tries to register with an empty username or password and asserts the endpoint returns 400 Bad Request. This tests that input validation is working.

### Watch Out

Integration tests require the server to be running. If you see connection errors, start the server first. The tests do not start the server for you.

Each test should use a unique username. If you run the tests multiple times without cleaning the database, the registration tests will fail with 409 Conflict because the username already exists. Either use unique names per test run, or clean the users table between runs.

The `json!` macro is from `serde_json`. It creates a `serde_json::Value` from a JSON-like syntax. The `reqwest::Client::post().json()` method serializes the value to JSON and sets the Content-Type header to `application/json`. You do not need to set headers manually.

The `#[tokio::test]` attribute is required for async tests. It sets up a Tokio runtime for the test function. Without it, the test would not compile because async functions need a runtime. The Tokio runtime provides the ability to use `.await` on futures. If you forget the attribute, the compiler gives an error about async functions not being allowed in test functions.

Test isolation is a challenge with integration tests. Each test in `test_register_user`, `test_login_user`, and `test_login_wrong_password` registers a new user in the database. These database rows persist after the test finishes. If you run the test suite twice, the second run fails because the usernames already exist. There are several ways to handle this: use a fresh database for each test run, generate random usernames with a timestamp, or clean the users table between test runs. For development, the simplest approach is to use unique usernames that you do not reuse.

A common pattern is to include a timestamp in the test username:

```rust
let timestamp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs();
let username = format!("testuser_{}", timestamp);
```

This guarantees uniqueness across test runs because each run has a different timestamp. The downside is that the test output is harder to read because the usernames are not predictable. For a code-along book, predictable usernames are better so the reader can follow along. Just remember to clean the database between practice runs.

If you run the integration tests while the server is using the same database as your development work, the test registrations pollute your development database. Consider running a second instance of the server with a separate database for testing. Or clean the users table after each test run using `psql -d ferrisfeed -c "DELETE FROM users;"`.

---

## Summary

**Chapters written:** 8

2.1 How password hashing works
2.2 Writing the hash_password function
2.3 Writing the verify_password function
2.4 Creating the registration endpoint
2.5 Creating the login endpoint
2.6 Adding session management with tower-sessions
2.7 Writing unit tests for password hashing
2.8 Writing integration tests for auth

**Approximate word count:** 12,200

**Key concepts:** argon2 password hashing, PHC string format, SaltString and OsRng for random salt generation, PasswordHash parsing and verification, Axum State extractor for database pool access, Axum Json extractor for request/response serialization, sqlx query_as with UserRow and LoginUserRow, INSERT with RETURNING for auto-generated IDs, fetch_one vs fetch_optional, unique constraint violation handling, consistent error messages for authentication failures, MemoryStore for in-memory session storage, SessionManagerLayer middleware configuration, #[cfg(test)] module for unit tests, reqwest integration tests against a running server.

---

## Last 500 Words of Chapter 2.8 (verbatim)

The `test_login_wrong_password` test also registers a user first. Then it sends a login request with the correct username but a wrong password. It asserts that:

- The response status is 401 Unauthorized.
- It does not check the response body because the body is just a string message.

The `expect("request failed")` calls are important. If the server is not running, reqwest will return an error because it cannot connect. The `expect` call converts that error into a panic with a clear message. Without it, the error would be hard to diagnose. When the test fails with "request failed: error sending request for url ...", you know immediately that the server is not running.

Each test uses a unique username. The tests use `testuser_1`, `loginuser_1`, and `wrongpwuser`. Using unique names prevents collisions when tests run in parallel or when you run the tests multiple times against the same database. If two tests try to register the same username, the second one gets a 409 Conflict error and fails.

Now run all the auth tests:

```bash
cargo test -p ferrisfeed-tests test_register_user test_login_user test_login_wrong_password -- --nocapture
```

You should see:

```
running 3 tests
test test_login_wrong_password ... ok
test test_register_user ... ok
test test_login_user ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

### Refactor and Try More

Add a test that registers the same user twice and asserts the second attempt returns 409 Conflict. This tests that the UNIQUE constraint on the username column is working correctly.

Add a test that tries to register with an empty username or password and asserts the endpoint returns 400 Bad Request. This tests that input validation is working.

### Watch Out

Integration tests require the server to be running. If you see connection errors, start the server first. The tests do not start the server for you.

Each test should use a unique username. If you run the tests multiple times without cleaning the database, the registration tests will fail with 409 Conflict because the username already exists. Either use unique names per test run, or clean the users table between runs.

The `json!` macro is from `serde_json`. It creates a `serde_json::Value` from a JSON-like syntax. The `reqwest::Client::post().json()` method serializes the value to JSON and sets the Content-Type header to `application/json`. You do not need to set headers manually.

The `#[tokio::test]` attribute is required for async tests. It sets up a Tokio runtime for the test function. Without it, the test would not compile because async functions need a runtime. The Tokio runtime provides the ability to use `.await` on futures. If you forget the attribute, the compiler gives an error about async functions not being allowed in test functions.

Test isolation is a challenge with integration tests. Each test in `test_register_user`, `test_login_user`, and `test_login_wrong_password` registers a new user in the database. These database rows persist after the test finishes. If you run the test suite twice, the second run fails because the usernames already exist. There are several ways to handle this: use a fresh database for each test run, generate random usernames with a timestamp, or clean the users table between test runs. For development, the simplest approach is to use unique usernames that you do not reuse.

A common pattern is to include a timestamp in the test username:

```rust
let timestamp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs();
let username = format!("testuser_{}", timestamp);
```

This guarantees uniqueness across test runs because each run has a different timestamp. The downside is that the test output is harder to read because the usernames are not predictable. For a code-along book, predictable usernames are better so the reader can follow along. Just remember to clean the database between practice runs.

If you run the integration tests while the server is using the same database as your development work, the test registrations pollute your development database. Consider running a second instance of the server with a separate database for testing. Or clean the users table after each test run using `psql -d ferrisfeed -c "DELETE FROM users;"`.
