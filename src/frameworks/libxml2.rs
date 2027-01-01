/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Additions to `libxml2.2.dylib`.
//!
//! Apps read and write the fields of libxml2's structures directly, so they
//! get the real iPhone OS library (see `HyperHLE_dylibs`). This only has what
//! later versions of iOS added to it. As that has to work on the same
//! structures, nothing may be kept on the host's side.

use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};
use crate::Environment;

/// `_private`, `type`, `name`, `children`, `last`, `parent`, `next` and `prev`
/// come first in `struct _xmlNode`.
/// <https://github.com/GNOME/libxml2/blob/v2.9.14/include/libxml/tree.h>
const NODE_DOC_INDEX: u32 = 8;
/// First fields of `struct _xmlXPathContext`.
/// <https://github.com/GNOME/libxml2/blob/v2.9.14/include/libxml/xpath.h>
const CONTEXT_DOC_INDEX: u32 = 0;
const CONTEXT_NODE_INDEX: u32 = 1;

/// New in libxml2 2.9.1.
/// <https://github.com/GNOME/libxml2/blob/v2.9.14/xpath.c>
fn xmlXPathSetContextNode(
    env: &mut Environment,
    node: ConstPtr<MutVoidPtr>,
    context: MutPtr<MutVoidPtr>,
) -> i32 {
    if node.is_null() || context.is_null() {
        return -1;
    }
    if env.mem.read(node + NODE_DOC_INDEX) != env.mem.read(context + CONTEXT_DOC_INDEX) {
        return -1;
    }
    env.mem
        .write(context + CONTEXT_NODE_INDEX, node.cast_mut().cast());
    0
}

pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/libxml2.2.dylib",
    aliases: &["/usr/lib/libxml2.dylib"],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};

const FUNCTIONS: FunctionExports = &[export_c_func!(xmlXPathSetContextNode(_, _))];
