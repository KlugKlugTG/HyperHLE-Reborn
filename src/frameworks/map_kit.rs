/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! MapKit geometry. Map rendering is not implemented.
//! <https://developer.apple.com/library/archive/documentation/UserExperience/Conceptual/LocationAwarenessPG/MapKit/MapKit.html>

use super::core_location::CLLocationCoordinate2D;
use crate::abi::{impl_GuestRet_for_large_struct, GuestArg};
use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::SafeRead;
use crate::Environment;
use std::f64::consts::TAU;

// MapKit uses a square Mercator projection with a north-west origin.
const WORLD: f64 = (1 << 28) as f64;

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
struct MKMapPoint {
    x: f64,
    y: f64,
}
unsafe impl SafeRead for MKMapPoint {}
impl_GuestRet_for_large_struct!(MKMapPoint);

impl GuestArg for MKMapPoint {
    const REG_COUNT: usize = 4;
    fn from_regs(regs: &[u32]) -> Self {
        Self {
            x: f64::from_regs(&regs[..2]),
            y: f64::from_regs(&regs[2..4]),
        }
    }
    fn to_regs(self, regs: &mut [u32]) {
        self.x.to_regs(&mut regs[..2]);
        self.y.to_regs(&mut regs[2..4]);
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
struct MKMapSize {
    width: f64,
    height: f64,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
struct MKMapRect {
    origin: MKMapPoint,
    size: MKMapSize,
}

impl GuestArg for MKMapRect {
    const REG_COUNT: usize = 8;
    fn from_regs(regs: &[u32]) -> Self {
        Self {
            origin: MKMapPoint::from_regs(&regs[..4]),
            size: MKMapSize {
                width: f64::from_regs(&regs[4..6]),
                height: f64::from_regs(&regs[6..8]),
            },
        }
    }
    fn to_regs(self, regs: &mut [u32]) {
        self.origin.to_regs(&mut regs[..4]);
        self.size.width.to_regs(&mut regs[4..6]);
        self.size.height.to_regs(&mut regs[6..8]);
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
struct MKCoordinateSpan {
    latitude_delta: f64,
    longitude_delta: f64,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
struct MKCoordinateRegion {
    center: CLLocationCoordinate2D,
    span: MKCoordinateSpan,
}
unsafe impl SafeRead for MKCoordinateRegion {}
impl_GuestRet_for_large_struct!(MKCoordinateRegion);

fn projected_point(coordinate: CLLocationCoordinate2D) -> MKMapPoint {
    if !coordinate.is_valid() {
        return MKMapPoint { x: -1.0, y: -1.0 };
    }
    // Apple clips valid polar coordinates to 85° before projection.
    let lat = coordinate.latitude.clamp(-85.0, 85.0).to_radians();
    MKMapPoint {
        x: (coordinate.longitude + 180.0) / 360.0 * WORLD,
        y: (0.5 - lat.sin().atanh() / TAU) * WORLD,
    }
}

fn latitude(y: f64) -> f64 {
    ((0.5 - y / WORLD) * TAU).sinh().atan().to_degrees()
}

fn coordinate(point: MKMapPoint) -> CLLocationCoordinate2D {
    // The map repeats horizontally. Keep both ends of the world distinct.
    let mut longitude = (point.x / WORLD * 360.0 - 180.0) % 360.0;
    if longitude > 180.0 {
        longitude -= 360.0;
    } else if longitude < -180.0 {
        longitude += 360.0;
    }
    CLLocationCoordinate2D {
        latitude: latitude(point.y),
        longitude,
    }
}

fn region(rect: MKMapRect) -> MKCoordinateRegion {
    let MKMapPoint { x, y } = rect.origin;
    let MKMapSize { width, height } = rect.size;
    // Inverse-project the midpoint and both edges independently. Derive
    // longitude span from width so crossing the date line preserves it.
    MKCoordinateRegion {
        center: coordinate(MKMapPoint {
            x: x + width / 2.0,
            y: y + height / 2.0,
        }),
        span: MKCoordinateSpan {
            latitude_delta: latitude(y) - latitude(y + height),
            longitude_delta: width / WORLD * 360.0,
        },
    }
}

fn MKMapPointForCoordinate(_env: &mut Environment, coord: CLLocationCoordinate2D) -> MKMapPoint {
    projected_point(coord)
}

fn MKCoordinateForMapPoint(_env: &mut Environment, point: MKMapPoint) -> CLLocationCoordinate2D {
    coordinate(point)
}

fn MKCoordinateRegionForMapRect(_env: &mut Environment, rect: MKMapRect) -> MKCoordinateRegion {
    region(rect)
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(MKMapPointForCoordinate(_)),
    export_c_func!(MKCoordinateForMapPoint(_)),
    export_c_func!(MKCoordinateRegionForMapRect(_)),
];

#[cfg(test)]
mod tests {
    use super::*;

    // Reference coordinates from iOS simulator probes.
    // https://github.com/OpenDive/Ycode/blob/main/specs/frameworks/mapkit/geometry.md
    // https://developer.apple.com/documentation/mapkit/mkmappoint
    // https://developer.apple.com/documentation/mapkit/mkcoordinateregion/init(_:)
    #[test]
    fn projection_and_polar_clipping() {
        let point = projected_point(CLLocationCoordinate2D {
            latitude: 37.3349,
            longitude: -122.009,
        });
        assert!((point.x - 43_241_223.691).abs() < 0.001);
        assert!((point.y - 104_169_776.187).abs() < 0.001);
        let pole = projected_point(CLLocationCoordinate2D {
            latitude: 90.0,
            longitude: 180.0,
        });
        assert!((pole.y - 439_674.402).abs() < 0.001);
        let inverse = coordinate(pole);
        assert!((inverse.latitude - 85.0).abs() < 1e-10);
        assert_eq!({ inverse.longitude }, 180.0);
        for (latitude, longitude) in [(91.0, 0.0), (0.0, -181.0), (f64::NAN, 0.0)] {
            let p = projected_point(CLLocationCoordinate2D {
                latitude,
                longitude,
            });
            assert_eq!((p.x, p.y), (-1.0, -1.0));
        }
    }

    #[test]
    fn region_projects_the_midpoint_and_crosses_the_date_line() {
        let mut rect = MKMapRect {
            origin: MKMapPoint { x: 0.0, y: 0.0 },
            size: MKMapSize {
                width: WORLD / 2.0,
                height: WORLD / 2.0,
            },
        };
        let northwest = region(rect);
        assert!((northwest.center.latitude - 66.513260).abs() < 1e-6);
        assert!((northwest.span.latitude_delta - 85.051129).abs() < 1e-6);
        assert_eq!({ northwest.center.longitude }, -90.0);
        rect.origin.x = WORLD * 0.875;
        let crossing = region(rect);
        assert_eq!({ crossing.center.longitude }, -135.0);
        assert_eq!({ crossing.span.longitude_delta }, 180.0);
    }

    #[test]
    fn arm_geometry_uses_double_fields_and_indirect_returns() {
        assert_eq!(<MKMapPoint as crate::abi::GuestRet>::SIZE_IN_MEM, Some(16));
        assert_eq!(
            <CLLocationCoordinate2D as crate::abi::GuestRet>::SIZE_IN_MEM,
            Some(16)
        );
        assert_eq!(
            <MKCoordinateRegion as crate::abi::GuestRet>::SIZE_IN_MEM,
            Some(32)
        );
        let mut words = [0u32; MKMapRect::REG_COUNT];
        for (field, value) in words.chunks_exact_mut(2).zip([1.5_f64, 2.5, 3.5, 4.5]) {
            value.to_regs(field);
        }
        let rect = MKMapRect::from_regs(&words);
        assert_eq!((rect.origin.x, rect.origin.y), (1.5, 2.5));
        assert_eq!((rect.size.width, rect.size.height), (3.5, 4.5));
    }
}
