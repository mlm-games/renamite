use glam::DVec2;
use renamite_animation::{Angle, Animated, AnimatedTransform};

#[test]
fn translation_bakes_into_child_position() {
    let mut parent = AnimatedTransform::identity();
    parent.position = Animated::new(DVec2::new(10.0, 20.0));

    let mut child = AnimatedTransform::identity();
    child.position = Animated::new(DVec2::new(5.0, 5.0));

    let baked = parent.compose_parent(&child);
    assert_eq!(baked.position.value_at(0.0), DVec2::new(15.0, 25.0));
    assert_eq!(baked.rotation.value_at(0.0), Angle(0.0));
    assert!(!baked.position.has_keys());
    assert!(!baked.rotation.has_keys());
}

#[test]
fn rotation_bakes_into_position_and_rotation() {
    let mut parent = AnimatedTransform::identity();
    parent.rotation = Animated::new(Angle(90.0));

    let mut child = AnimatedTransform::identity();
    child.position = Animated::new(DVec2::new(10.0, 0.0));

    let baked = parent.compose_parent(&child);
    let sample = baked.sample(0.0);
    assert!(sample.position.x.abs() < 1e-9, "{:?}", sample.position);
    assert!(
        (sample.position.y - 10.0).abs() < 1e-9,
        "{:?}",
        sample.position
    );
    assert!((sample.rotation_deg - 90.0).abs() < 1e-9);
}

#[test]
fn nonuniform_scale_and_skew_compose_exactly() {
    let mut parent = AnimatedTransform::identity();
    parent.scale = Animated::new(DVec2::new(200.0, 50.0));
    parent.position = Animated::new(DVec2::new(3.0, -4.0));
    parent.anchor = Animated::new(DVec2::new(1.0, 2.0));

    let mut child = AnimatedTransform::identity();
    child.rotation = Animated::new(Angle(30.0));
    child.position = Animated::new(DVec2::new(10.0, 5.0));
    child.skew = Animated::new(15.0);

    let baked = parent.compose_parent(&child);
    let expected = parent.sample(0.0).affine() * child.sample(0.0).affine();
    let actual = baked.sample(0.0).affine();
    for (expected, actual) in expected.as_coeffs().iter().zip(actual.as_coeffs().iter()) {
        assert!((expected - actual).abs() < 1e-9, "{expected} vs {actual}");
    }
}

#[test]
fn parent_keys_are_followed_by_the_child() {
    let mut parent = AnimatedTransform::identity();
    parent
        .position
        .set_key(renamite_animation::Frame(0), DVec2::ZERO);
    parent
        .position
        .set_key(renamite_animation::Frame(10), DVec2::new(20.0, 0.0));

    let child = AnimatedTransform::identity();
    let baked = parent.compose_parent(&child);
    assert_eq!(baked.position.value_at(0.0), DVec2::ZERO);
    assert_eq!(baked.position.value_at(10.0), DVec2::new(20.0, 0.0));
}
