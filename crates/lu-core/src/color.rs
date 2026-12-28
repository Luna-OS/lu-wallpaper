//! Colour controls for videos, pictures and GIFs.
//!
//! The ranges (-100 to 100) and formulas follow mpv, which Lively uses for the same sliders, so
//! saved values look the same here. The result is a 3x4 matrix plus gamma for the pixel shader.

/// Raw slider values, 0 is neutral.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct ColorControls {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
    pub gamma: f32,
}

/// `rgb_out = pow(matrix * (rgb, 1), inv_gamma)`
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ColorMatrix {
    pub rows: [[f32; 4]; 3],
    pub inv_gamma: f32,
}

// BT.709 luma weights.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
const CB: f32 = 1.8556;
const CR: f32 = 1.5748;

impl ColorControls {
    /// Neutral controls let the renderer skip the shader pass altogether.
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    pub fn matrix(&self) -> ColorMatrix {
        let contrast = (self.contrast + 100.0) / 100.0;
        let saturation = (self.saturation + 100.0) / 100.0;
        let brightness = self.brightness / 100.0;
        let (sin, cos) = (self.hue / 100.0 * std::f32::consts::PI).sin_cos();

        // RGB -> YCbCr
        let y = LUMA;
        let cb = [-LUMA[0] / CB, -LUMA[1] / CB, (1.0 - LUMA[2]) / CB];
        let cr = [(1.0 - LUMA[0]) / CR, -LUMA[1] / CR, -LUMA[2] / CR];
        // Rotate and scale the chroma plane.
        let mix = |a: f32, b: f32| -> [f32; 3] {
            std::array::from_fn(|i| (cb[i] * a + cr[i] * b) * saturation)
        };
        let cb2 = mix(cos, -sin);
        let cr2 = mix(sin, cos);
        // YCbCr -> RGB
        let row = |kb: f32, kr: f32| -> [f32; 4] {
            let v: [f32; 3] =
                std::array::from_fn(|i| (y[i] + kb * cb2[i] + kr * cr2[i]) * contrast);
            [v[0], v[1], v[2], brightness]
        };
        ColorMatrix {
            rows: [
                row(0.0, CR),
                row(-LUMA[2] * CB / LUMA[1], -LUMA[0] * CR / LUMA[1]),
                row(CB, 0.0),
            ],
            inv_gamma: 1.0 / (8f32.ln() * self.gamma / 100.0).exp(),
        }
    }
}

impl ColorMatrix {
    /// CPU version of the shader.
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| {
            let r = &self.rows[i];
            let v = r[0] * rgb[0] + r[1] * rgb[1] + r[2] * rgb[2] + r[3];
            v.clamp(0.0, 1.0).powf(self.inv_gamma)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn neutral_is_identity() {
        let c = ColorControls::default();
        assert!(c.is_neutral());
        close(c.matrix().apply([0.2, 0.5, 0.9]), [0.2, 0.5, 0.9]);
    }

    #[test]
    fn no_saturation_is_grey() {
        let c = ColorControls {
            saturation: -100.0,
            ..Default::default()
        };
        let out = c.matrix().apply([1.0, 0.0, 0.0]);
        close(out, [LUMA[0]; 3]);
    }

    #[test]
    fn hue_keeps_grey_and_moves_colour() {
        let c = ColorControls {
            hue: 50.0,
            ..Default::default()
        };
        close(c.matrix().apply([0.5, 0.5, 0.5]), [0.5, 0.5, 0.5]);
        assert!(c.matrix().apply([0.8, 0.2, 0.2])[0] < 0.6);
    }

    #[test]
    fn brightness_contrast_gamma() {
        let up = ColorControls {
            brightness: 10.0,
            ..Default::default()
        };
        close(up.matrix().apply([0.5; 3]), [0.6; 3]);
        let flat = ColorControls {
            contrast: -100.0,
            ..Default::default()
        };
        close(flat.matrix().apply([0.9; 3]), [0.0; 3]);
        let gamma = ColorControls {
            gamma: 100.0,
            ..Default::default()
        };
        close(
            gamma.matrix().apply([0.125; 3]),
            [0.125f32.powf(1.0 / 8.0); 3],
        );
    }
}
