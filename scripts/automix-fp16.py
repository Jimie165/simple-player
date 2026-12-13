"""Converts an AutoMix ONNX model to float16 weights, keeping float32 inputs and outputs."""

import sys
import warnings

import onnx
from onnxconverter_common import float16

# Weights below the float16 range are clamped by design; the per-weight warnings are noise.
warnings.filterwarnings("ignore", message="the float32 number")
source, destination = sys.argv[1:]
onnx.save(float16.convert_float_to_float16(onnx.load(source), keep_io_types=True), destination)
