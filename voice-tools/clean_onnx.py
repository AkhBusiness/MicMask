"""Takes the notes PyTorch leaves in a model file out of it.

  python clean_onnx.py <model.onnx> ...

When PyTorch writes a model down, it notes for every step which line of which Python file
made it. Those notes hold the full path of the folder the work was done in, which is nobody
else's business and which the model does not need. Notes whose name starts with "micmask."
are ours and stay.
"""
import sys

import onnx


def forget_folders(model):
    """Removes PyTorch's notes from a loaded model. Returns how many were removed."""
    removed = 0

    def clean(graph):
        nonlocal removed
        for node in graph.node:
            removed += len(node.metadata_props) + bool(node.doc_string)
            del node.metadata_props[:]
            node.doc_string = ""
            for attribute in node.attribute:
                if attribute.HasField("g"):
                    clean(attribute.g)
                for inner in attribute.graphs:
                    clean(inner)
        for value in list(graph.value_info) + list(graph.input) + list(graph.output):
            removed += len(value.metadata_props) + bool(value.doc_string)
            del value.metadata_props[:]
            value.doc_string = ""
        for weight in graph.initializer:
            removed += len(weight.metadata_props) + bool(weight.doc_string)
            del weight.metadata_props[:]
            weight.doc_string = ""
        removed += len(graph.metadata_props) + bool(graph.doc_string)
        del graph.metadata_props[:]
        graph.doc_string = ""

    clean(model.graph)
    for function in model.functions:
        removed += len(function.metadata_props) + bool(function.doc_string)
        del function.metadata_props[:]
        function.doc_string = ""
        for node in function.node:
            removed += len(node.metadata_props) + bool(node.doc_string)
            del node.metadata_props[:]
            node.doc_string = ""
    ours = [note for note in model.metadata_props if note.key.startswith("micmask.")]
    removed += len(model.metadata_props) - len(ours)
    del model.metadata_props[:]
    model.metadata_props.extend(ours)
    return removed


if __name__ == "__main__":
    for path in sys.argv[1:]:
        model = onnx.load(path)
        count = forget_folders(model)
        onnx.save(model, path)
        print(path, "-", count, "notes removed")
