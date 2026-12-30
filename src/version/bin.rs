// Allow the crate to have a non-snake-case name (touchHLE).
// This also allows items in the crate to have non-snake-case names.
#![allow(non_snake_case)]

pub fn main() {
    let mut args = std::env::args();
    let _ = args.next().unwrap(); // skip argv[0]
    match (args.next(), args.next()) {
        (Some(x), None) if x == "--branding" => println!("{}", touchHLE_version::branding()),
        (Some(x), None) if x == "--android-id-suffix" => {
            println!("{}", touchHLE_version::android_id_suffix())
        }
        (None, _) => println!("{}", touchHLE_version::VERSION),
        _ => panic!(),
    }
}
