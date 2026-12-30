use std::ops::Range;

use rand::{Rng, RngExt};

use crate::material::{Dielectric, Lambertian, Material, Metal};
use crate::objects::{Hit, Sphere};
use crate::ray::Ray;
use crate::vec3::{random_color, Color, Point3, Vec3};

#[derive(Debug)]
pub struct World {
    ground: Sphere,
    spheres: Vec<Sphere>,
    root: Node,
}

impl World {
    pub fn random_scene(rng: &mut impl Rng) -> Self {
        let mut spheres = Vec::new();

        let ground_material = Material::Lambertian(Lambertian::new(Color::new(0.5, 0.5, 0.5)));
        let ground = Sphere::new(Vec3::new(0.0, -1000.0, 0.0), 1000.0, ground_material);

        for a in -11..11 {
            for b in -11..11 {
                let choose_mat = rng.random::<f32>();
                let center = Point3::new(
                    a as f32 + 0.9 * rng.random::<f32>(),
                    0.2,
                    b as f32 + 0.9 * rng.random::<f32>(),
                );

                if (center - Point3::new(4.0, 0.2, 0.0)).length() > 0.9 {
                    if choose_mat < 0.8 {
                        // Diffuse
                        let albedo = random_color(rng) * random_color(rng);
                        let sphere_material = Material::Lambertian(Lambertian::new(albedo));
                        spheres.push(Sphere::new(center, 0.2, sphere_material));
                    } else if choose_mat < 0.95 {
                        // Metal
                        let albedo = Vec3::new(
                            rng.random_range(0.5..=1.0),
                            rng.random_range(0.5..=1.0),
                            rng.random_range(0.5..=1.0),
                        );
                        let fuzz = rng.random_range(0.0..=0.5);
                        let sphere_material = Material::Metal(Metal::new(albedo, fuzz));
                        spheres.push(Sphere::new(center, 0.2, sphere_material));
                    } else {
                        // Glass
                        let sphere_material = Material::Dielectric(Dielectric::new(1.5));
                        spheres.push(Sphere::new(center, 0.2, sphere_material));
                    }
                }
            }
        }

        let material1 = Material::Dielectric(Dielectric::new(1.5));
        spheres.push(Sphere::new(Point3::new(0.0, 1.0, 0.0), 1.0, material1));

        let material2 = Material::Lambertian(Lambertian::new(Color::new(0.4, 0.2, 0.1)));
        spheres.push(Sphere::new(Point3::new(-4.0, 1.0, 0.0), 1.0, material2));

        let material3 = Material::Metal(Metal::new(Color::new(0.7, 0.6, 0.5), 0.0));
        spheres.push(Sphere::new(Point3::new(4.0, 1.0, 0.0), 1.0, material3));

        // The ground intersects every subdivision. Test it separately.
        let root = Node::build(&mut spheres);
        Self {
            ground,
            spheres,
            root,
        }
    }

    pub fn hit(&self, ray: &Ray, mut ray_t: Range<f32>) -> Option<Hit> {
        let mut closest = self.ground.hit(ray, ray_t.clone());
        if let Some(hit) = &closest {
            ray_t.end = hit.distance;
        }
        self.root
            .visit(&self.spheres, ray, &mut ray_t, &mut closest);
        closest
    }
}

/// A bounding volume hierarchy built once for the static scene. Each node
/// covers a contiguous slice, divided in half along its longest axis.
#[derive(Debug)]
struct Node {
    min: Point3,
    max: Point3,
    children: Option<Box<[Node; 2]>>,
}

impl Node {
    fn build(spheres: &mut [Sphere]) -> Self {
        let mut min = Point3::splat(f32::INFINITY);
        let mut max = Point3::splat(f32::NEG_INFINITY);
        for sphere in spheres.iter() {
            min = min.min(sphere.center - sphere.radius);
            max = max.max(sphere.center + sphere.radius);
        }
        let children = (spheres.len() > 8).then(|| {
            let axis = (max - min).max_position();
            let middle = spheres.len() / 2;
            spheres
                .select_nth_unstable_by(middle, |a, b| a.center[axis].total_cmp(&b.center[axis]));
            let (left, right) = spheres.split_at_mut(middle);
            Box::new([Self::build(left), Self::build(right)])
        });
        Self { min, max, children }
    }

    fn visit(
        &self,
        spheres: &[Sphere],
        ray: &Ray,
        range: &mut Range<f32>,
        closest: &mut Option<Hit>,
    ) {
        // Intersect the three slabs, handling parallel rays without 0 / 0.
        let (mut near, mut far) = (range.start, range.end);
        for i in 0..3 {
            let origin = ray.origin[i];
            let dir = ray.direction[i];
            if dir == 0.0 {
                if origin < self.min[i] || origin > self.max[i] {
                    return;
                }
                continue;
            }
            let a = (self.min[i] - origin) / dir;
            let b = (self.max[i] - origin) / dir;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return;
            }
        }
        if let Some(children) = &self.children {
            let (left, right) = spheres.split_at(spheres.len() / 2);
            children[0].visit(left, ray, range, closest);
            children[1].visit(right, ray, range, closest);
        } else {
            for sphere in spheres {
                if let Some(hit) = sphere.hit(ray, range.clone()) {
                    range.end = hit.distance;
                    *closest = Some(hit);
                }
            }
        }
    }
}

#[test]
fn hierarchy_matches_linear_search() {
    use rand::{rngs::SmallRng, SeedableRng};
    let mut rng = SmallRng::seed_from_u64(42);
    let world = World::random_scene(&mut rng);
    for i in 0..4096 {
        let origin = Vec3::new(
            rng.random_range(-12.0..12.0),
            2.0,
            rng.random_range(-12.0..12.0),
        );
        let direction = if i % 2 == 0 {
            -Vec3::Y
        } else {
            crate::vec3::random_unit_vector(&mut rng)
        };
        let ray = Ray::new(origin, direction);
        let range = 0.001..f32::INFINITY;
        let expected = std::iter::once(&world.ground)
            .chain(&world.spheres)
            .filter_map(|s| s.hit(&ray, range.clone()).map(|h| h.distance))
            .min_by(f32::total_cmp);
        assert_eq!(world.hit(&ray, range).map(|h| h.distance), expected);
    }
}
