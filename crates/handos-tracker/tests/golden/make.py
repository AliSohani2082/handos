"""Writes network.tflite, a small network with every kind of step that MediaPipe's models for hands have, and
results.bin, what Google's LiteRT makes of a picture with it.

    uv run --no-project --with ai-edge-litert --with flatbuffers --with numpy make.py
"""
from pathlib import Path

import flatbuffers
import numpy as np
from ai_edge_litert import schema_py_generated as tfl
from ai_edge_litert.interpreter import Interpreter

HERE = Path(__file__).parent
SIDE = 32
WHOLE, HALF, INT = 0, 1, 2  # tensor types
NONE, RELU6 = 0, 3

random = np.random.default_rng(1)
tensors, buffers, operations, codes = [], [tfl.BufferT()], [], []


def tensor(shape, kind=WHOLE, data=None):
    made = tfl.TensorT()
    made.shape, made.type, made.name = list(shape), kind, f"t{len(tensors)}"
    if data is not None:
        made.buffer = len(buffers)
        buffers.append(tfl.BufferT())
        buffers[-1].data = np.frombuffer(data.tobytes(), np.uint8)
    tensors.append(made)
    return len(tensors) - 1


def operation(name, inputs, shape, options=None):
    code = getattr(tfl.BuiltinOperator, name)
    if code not in codes:
        codes.append(code)
    made = tfl.OperatorT()
    made.opcodeIndex, made.inputs, made.outputs = codes.index(code), inputs, [tensor(shape)]
    if options:
        kind, values = options
        made.builtinOptionsType = getattr(tfl.BuiltinOptions, kind)
        made.builtinOptions = getattr(tfl, kind + "T")()
        for key, value in values.items():
            setattr(made.builtinOptions, key, value)
    operations.append(made)
    return made.outputs[0]


def weights(shape, size=1.0):
    numbers = (random.normal(size=shape) * size).astype(np.float16)
    return operation("DEQUANTIZE", [tensor(shape, HALF, numbers)], shape)


def shape(layer):
    return tensors[layer].shape


def convolution(layer, channels, side=1, step=1, after=NONE):
    _, rows, _, depth = shape(layer)
    kernel = weights([channels, side, side, depth], 1.5 / (side * depth**0.5))
    return operation("CONV_2D", [layer, kernel, weights([channels], 0.5)], [1, rows // step, rows // step, channels],
                     ("Conv2DOptions", {"strideW": step, "strideH": step, "fusedActivationFunction": after}))


def depthwise(layer, side, step=1, after=NONE):
    _, rows, _, channels = shape(layer)
    kernel = weights([1, side, side, channels], 1.5 / side)
    return operation("DEPTHWISE_CONV_2D", [layer, kernel, weights([channels], 0.5)],
                     [1, rows // step, rows // step, channels],
                     ("DepthwiseConv2DOptions", {"strideW": step, "strideH": step, "depthMultiplier": 1,
                                                 "fusedActivationFunction": after}))


def add(a, b):
    return operation("ADD", [a, b], shape(a), ("AddOptions", {}))


def prelu(layer):
    return operation("PRELU", [layer, weights([1, 1, shape(layer)[-1]], 0.3)], shape(layer))


def smaller(layer, channels):
    _, rows, _, depth = shape(layer)
    pooled = operation("MAX_POOL_2D", [layer], [1, rows // 2, rows // 2, depth],
                       ("Pool2DOptions", {"strideW": 2, "strideH": 2, "filterWidth": 2, "filterHeight": 2}))
    zeros = tensor([4, 2], INT, np.array([[0, 0], [0, 0], [0, 0], [0, channels - depth]], np.int32))
    return operation("PAD", [pooled, zeros], [1, rows // 2, rows // 2, channels], ("PadOptions", {}))


def larger(layer):
    _, rows, _, depth = shape(layer)
    size = tensor([2], INT, np.array([2 * rows] * 2, np.int32))
    return operation("RESIZE_BILINEAR", [layer, size], [1, 2 * rows, 2 * rows, depth],
                     ("ResizeBilinearOptions", {"halfPixelCenters": True}))


def listed(layer, each):
    wanted = [1, int(np.prod(shape(layer))) // each, each]
    return operation("RESHAPE", [layer, tensor([3], INT, np.array(wanted, np.int32))], wanted)


def dense(layer, channels):
    kernel = weights([channels, shape(layer)[-1]], 0.3)
    return operation("FULLY_CONNECTED", [layer, kernel, weights([channels], 0.5)], [1, channels],
                     ("FullyConnectedOptions", {}))


picture = tensor([1, SIDE, SIDE, 3])
# As in the model that finds palms,
a = prelu(convolution(picture, 16, side=5, step=2))
a = prelu(add(a, convolution(depthwise(a, 5), 16)))
b = prelu(add(smaller(a, 32), convolution(depthwise(a, 5, step=2), 32)))
c = prelu(convolution(depthwise(b, 5, step=2), 32))
d = add(b, prelu(convolution(larger(c), 32)))
# and in the one that finds the points of a hand.
e = convolution(convolution(picture, 20, side=3, step=2, after=RELU6), 16)
f = convolution(depthwise(convolution(e, 72, after=RELU6), 3, step=2, after=RELU6), 32)
f = add(convolution(depthwise(convolution(f, 72, after=RELU6), 3, after=RELU6), 32), f)
f = add(d, f)
mean = operation("MEAN", [convolution(f, 40, after=RELU6), tensor([2], INT, np.array([1, 2], np.int32))], [1, 40],
                 ("ReducerOptions", {}))
outputs = [
    operation("CONCATENATION", [listed(convolution(f, 12), 6), listed(convolution(c, 36), 6)], [1, 224, 6],
              ("ConcatenationOptions", {"axis": 1})),
    operation("LOGISTIC", [dense(mean, 1)], [1, 1]),
    dense(mean, 63),
]

graph = tfl.SubGraphT()
graph.tensors, graph.operators, graph.inputs, graph.outputs = tensors, operations, [picture], outputs
model = tfl.ModelT()
model.version, model.subgraphs, model.buffers, model.operatorCodes = 3, [graph], buffers, []
for code in codes:
    made = tfl.OperatorCodeT()
    made.builtinCode, made.deprecatedBuiltinCode, made.version = code, code, 1
    model.operatorCodes.append(made)
builder = flatbuffers.Builder(1 << 16)
builder.Finish(model.Pack(builder), b"TFL3")
(HERE / "network.tflite").write_bytes(builder.Output())

interpreter = Interpreter(model_path=str(HERE / "network.tflite"), num_threads=1)
interpreter.allocate_tensors()
y, x, channel = np.meshgrid(range(SIDE), range(SIDE), range(3), indexing="ij")
values = (x * 37 + y * 91 + channel * 53 + x * y) % 256
interpreter.set_tensor(interpreter.get_input_details()[0]["index"], (values / 255).astype(np.float32)[None])
interpreter.invoke()
results = [interpreter.get_tensor(output["index"]).ravel() for output in interpreter.get_output_details()]
for result in results:
    print(len(result), "numbers from", result.min(), "to", result.max())
(HERE / "results.bin").write_bytes(np.concatenate(results).astype("<f4").tobytes())
