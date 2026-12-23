/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Guest implementations of Darwin's split system libraries.
pub mod cache;
pub mod corecrypto;
pub mod dnsinfo;
pub mod launch;
pub mod removefile;
pub mod sandbox;
pub mod xpc;

#[derive(Default)]
pub struct State {
    cache: cache::State,
    corecrypto: corecrypto::State,
    dnsinfo: dnsinfo::State,
    launch: launch::State,
    removefile: removefile::State,
    xpc: xpc::State,
}
