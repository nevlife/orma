# Software License Agreement (BSD License)
#
# Copyright (c) 2008, Willow Garage, Inc.
# All rights reserved.
#
# Redistribution and use in source and binary forms, with or without
# modification, are permitted provided that the following conditions
# are met:
#
#  * Redistributions of source code must retain the above copyright
#    notice, this list of conditions and the following disclaimer.
#  * Redistributions in binary form must reproduce the above
#    copyright notice, this list of conditions and the following
#    disclaimer in the documentation and/or other materials provided
#    with the distribution.
#  * Neither the name of Willow Garage, Inc. nor the names of its
#    contributors may be used to endorse or promote products derived
#    from this software without specific prior written permission.
#
# THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
# "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
# LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS
# FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
# COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT,
# INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING,
# BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
# LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
# CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
# LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN
# ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
# POSSIBILITY OF SUCH DAMAGE.
#
# Copyright (c) 2011, Dirk Thomas, TU Darmstadt
# All rights reserved.
#
# Redistribution and use in source and binary forms, with or without
# modification, are permitted provided that the following conditions
# are met:
#
#   * Redistributions of source code must retain the above copyright
#     notice, this list of conditions and the following disclaimer.
#   * Redistributions in binary form must reproduce the above
#     copyright notice, this list of conditions and the following
#     disclaimer in the documentation and/or other materials provided
#     with the distribution.
#   * Neither the name of the TU Darmstadt nor the names of its
#     contributors may be used to endorse or promote products derived
#     from this software without specific prior written permission.
#
# THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
# "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
# LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS
# FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
# COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT,
# INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING,
# BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
# LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
# CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
# LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN
# ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
# POSSIBILITY OF SUCH DAMAGE.

"""Graphviz `dot` layouts drawn as Qt items, and a view to pan and zoom them: the parts of
qt_dotgraph 2.7.6 and rqt_graph 1.5.6 (ROS 2 Jazzy, BSD) the Graph tab uses, so that it runs
without ROS. Their code, with the imports of the files joined at the top."""

import codecs
import os
import sys
from urllib.request import quote

import pydot
from python_qt_binding.QtCore import QPointF, QRectF, Qt
from python_qt_binding.QtGui import QBrush, QColor, QFont, QPainterPath, QPen, QPolygonF, QTransform
from python_qt_binding.QtWidgets import (
    QAbstractGraphicsShapeItem,
    QGraphicsEllipseItem,
    QGraphicsItemGroup,
    QGraphicsPathItem,
    QGraphicsPolygonItem,
    QGraphicsRectItem,
    QGraphicsSimpleTextItem,
    QGraphicsView,
)


class GraphItem(QGraphicsItemGroup):
    _COLOR_BLACK = QColor(0, 0, 0)
    _COLOR_BLUE = QColor(0, 0, 204)
    _COLOR_GREEN = QColor(0, 170, 0)
    _COLOR_ORANGE = QColor(255, 165, 0)
    _COLOR_RED = QColor(255, 0, 0)
    _COLOR_TEAL = QColor(0, 170, 170)

    _LABEL_FONT = QFont("sans", weight=QFont.Weight.Light)

    def __init__(self, highlight_level, parent=None):
        super(GraphItem, self).__init__(parent)
        self._highlight_level = highlight_level
        # use device depended font size to produce
        GraphItem._LABEL_FONT.setPixelSize(11)


class QGraphicsBox3dItem(QAbstractGraphicsShapeItem):
    def __init__(self, bounding_box):
        super(QGraphicsBox3dItem, self).__init__()
        self._bounding_box = bounding_box

    def boundingRect(self):
        return self._bounding_box

    def paint(self, painter, option, widget):
        # Main rectangle
        rectangle = QRectF(
            self._bounding_box.topLeft().x(),
            self._bounding_box.topLeft().y() + self._bounding_box.height() * 0.1,
            self._bounding_box.width() - self._bounding_box.height() * 0.1,
            self._bounding_box.height() - self._bounding_box.height() * 0.1,
        )
        painter.drawRect(rectangle)
        # Top line
        painter.drawLine(
            int(rectangle.topLeft().x() + self._bounding_box.height() * 0.1),
            int(self._bounding_box.topLeft().y()),
            int(self._bounding_box.topRight().x()),
            int(self._bounding_box.topRight().y()),
        )
        # Top left corner
        painter.drawLine(
            int(rectangle.topLeft().x() + self._bounding_box.height() * 0.1),
            int(self._bounding_box.topLeft().y()),
            int(self._bounding_box.topLeft().x() + 1),
            int(rectangle.topLeft().y()),
        )
        # Top right corner
        painter.drawLine(
            int(self._bounding_box.topRight().x()),
            int(self._bounding_box.topRight().y()),
            int(rectangle.topRight().x()),
            int(rectangle.topRight().y()),
        )
        # Bottom right corner
        painter.drawLine(
            int(rectangle.bottomRight().x() + 1),
            int(rectangle.bottomRight().y() - 1),
            int(self._bounding_box.bottomRight().x()),
            int(rectangle.bottomRight().y() - self._bounding_box.height() * 0.1),
        )
        # Right line
        painter.drawLine(
            int(self._bounding_box.topRight().x()),
            int(self._bounding_box.topRight().y()),
            int(self._bounding_box.topRight().x()),
            int(self._bounding_box.bottomRight().y() - self._bounding_box.height() * 0.1),
        )


class NodeItem(GraphItem):
    def __init__(
        self,
        highlight_level,
        bounding_box,
        label,
        shape,
        color=None,
        parent=None,
        label_pos=None,
        tooltip=None,
    ):
        super(NodeItem, self).__init__(highlight_level, parent)

        self._default_color = self._COLOR_BLACK if color is None else color
        self._brush = QBrush(self._default_color)
        self._label_pen = QPen()
        self._label_pen.setColor(self._default_color)
        self._label_pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
        self._ellipse_pen = QPen(self._label_pen)
        self._ellipse_pen.setWidth(1)

        self._incoming_edges = set()
        self._outgoing_edges = set()

        self.parse_shape(shape, bounding_box)
        self.addToGroup(self._graphics_item)

        self._label = QGraphicsSimpleTextItem(label)
        self._label.setFont(GraphItem._LABEL_FONT)
        label_rect = self._label.boundingRect()
        if label_pos is None:
            label_rect.moveCenter(bounding_box.center())
        else:
            label_rect.moveCenter(label_pos)
        self._label.setPos(label_rect.x(), label_rect.y())
        self.addToGroup(self._label)
        if tooltip is not None:
            self.setToolTip(tooltip)

        self.set_node_color()

        self.setAcceptHoverEvents(True)

        self.hovershape = None

    def parse_shape(self, shape, bounding_box):
        if shape in ("box", "rect", "rectangle"):
            self._graphics_item = QGraphicsRectItem(bounding_box)
        elif shape in ("ellipse", "oval", "circle"):
            self._graphics_item = QGraphicsEllipseItem(bounding_box)
        elif shape in ("box3d",):
            self._graphics_item = QGraphicsBox3dItem(bounding_box)
        else:
            print("Invalid shape '%s', defaulting to ellipse" % shape, file=sys.stderr)
            self._graphics_item = QGraphicsEllipseItem(bounding_box)

    def set_hovershape(self, newhovershape):
        self.hovershape = newhovershape

    def shape(self):
        if self.hovershape is not None:
            path = QPainterPath()
            path.addRect(self.hovershape)
            return path
        else:
            return super(self.__class__, self).shape()

    def add_incoming_edge(self, edge):
        self._incoming_edges.add(edge)

    def add_outgoing_edge(self, edge):
        self._outgoing_edges.add(edge)

    def set_node_color(self, color=None):
        if color is None:
            color = self._default_color

        self._brush.setColor(color)
        self._ellipse_pen.setColor(color)
        self._label_pen.setColor(color)

        self._graphics_item.setPen(self._ellipse_pen)
        self._label.setBrush(self._brush)
        self._label.setPen(self._label_pen)

    def hoverEnterEvent(self, event):
        # hovered node item in red
        self.set_node_color(self._COLOR_RED)

        if self._highlight_level > 1:
            cyclic_edges = self._incoming_edges.intersection(self._outgoing_edges)
            # incoming edges in blue
            incoming_nodes = set()
            for incoming_edge in self._incoming_edges.difference(cyclic_edges):
                incoming_edge.set_node_color(self._COLOR_BLUE)
                incoming_edge.set_label_color(self._COLOR_BLUE)
                if incoming_edge.from_node != self:
                    incoming_nodes.add(incoming_edge.from_node)
            # outgoing edges in green
            outgoing_nodes = set()
            for outgoing_edge in self._outgoing_edges.difference(cyclic_edges):
                outgoing_edge.set_node_color(self._COLOR_GREEN)
                outgoing_edge.set_label_color(self._COLOR_GREEN)
                if outgoing_edge.to_node != self:
                    outgoing_nodes.add(outgoing_edge.to_node)
            # incoming/outgoing edges in teal
            for edge in cyclic_edges:
                edge.set_node_color(self._COLOR_TEAL)

            if self._highlight_level > 2:
                cyclic_nodes = incoming_nodes.intersection(outgoing_nodes)
                # incoming nodes in blue
                for incoming_node in incoming_nodes.difference(cyclic_nodes):
                    incoming_node.set_node_color(self._COLOR_BLUE)
                # outgoing nodes in green
                for outgoing_node in outgoing_nodes.difference(cyclic_nodes):
                    outgoing_node.set_node_color(self._COLOR_GREEN)
                # incoming/outgoing nodes in teal
                for node in cyclic_nodes:
                    node.set_node_color(self._COLOR_TEAL)

    def hoverLeaveEvent(self, event):
        self.set_node_color()
        if self._highlight_level > 1:
            for incoming_edge in self._incoming_edges:
                incoming_edge.set_node_color()
                incoming_edge.set_label_color()
                if self._highlight_level > 2 and incoming_edge.from_node != self:
                    incoming_edge.from_node.set_node_color()
            for outgoing_edge in self._outgoing_edges:
                outgoing_edge.set_node_color()
                outgoing_edge.set_label_color()
                if self._highlight_level > 2 and outgoing_edge.to_node != self:
                    outgoing_edge.to_node.set_node_color()


class EdgeItem(GraphItem):
    _qt_pen_styles = {
        "dashed": Qt.PenStyle.DashLine,
        "dotted": Qt.PenStyle.DotLine,
        "solid": Qt.PenStyle.SolidLine,
    }

    def __init__(
        self,
        highlight_level,
        spline,
        label_center,
        label,
        from_node,
        to_node,
        parent=None,
        penwidth=1,
        edge_color=None,
        style="solid",
        edgetooltip=None,
    ):
        super(EdgeItem, self).__init__(highlight_level, parent)

        self.from_node = from_node
        self.from_node.add_outgoing_edge(self)
        self.to_node = to_node
        self.to_node.add_incoming_edge(self)

        self._default_edge_color = self._COLOR_BLACK
        if edge_color is not None:
            self._default_edge_color = edge_color

        self._default_text_color = self._COLOR_BLACK
        self._default_color = self._COLOR_BLACK
        self._text_brush = QBrush(self._default_color)
        self._shape_brush = QBrush(self._default_color)
        if style in ["dashed", "dotted"]:
            self._shape_brush = QBrush(Qt.transparent)
        self._label_pen = QPen()
        self._label_pen.setColor(self._default_text_color)
        self._label_pen.setJoinStyle(Qt.PenJoinStyle.RoundJoin)
        self._edge_pen = QPen(self._label_pen)
        self._edge_pen.setWidth(penwidth)
        self._edge_pen.setColor(self._default_edge_color)
        self._edge_pen.setStyle(self._qt_pen_styles.get(style, Qt.PenStyle.SolidLine))

        self._sibling_edges = set()

        self._label = None
        if label is not None:
            self._label = QGraphicsSimpleTextItem(label)
            self._label.setFont(GraphItem._LABEL_FONT)
            label_rect = self._label.boundingRect()
            label_rect.moveCenter(label_center)
            self._label.setPos(label_rect.x(), label_rect.y())
            self._label.hoverEnterEvent = self._handle_hoverEnterEvent
            self._label.hoverLeaveEvent = self._handle_hoverLeaveEvent
            self._label.setAcceptHoverEvents(True)

        # spline specification according to
        # http://www.graphviz.org/doc/info/attrs.html#k:splineType
        coordinates = spline.split(" ")
        # extract optional end_point
        end_point = None
        if coordinates[0].startswith("e,"):
            parts = coordinates.pop(0)[2:].split(",")
            end_point = QPointF(float(parts[0]), -float(parts[1]))
        # extract optional start_point
        if coordinates[0].startswith("s,"):
            parts = coordinates.pop(0).split(",")

        # first point
        parts = coordinates.pop(0).split(",")
        point = QPointF(float(parts[0]), -float(parts[1]))
        path = QPainterPath(point)

        while len(coordinates) > 2:
            # extract triple of points for a cubic spline
            parts = coordinates.pop(0).split(",")
            point1 = QPointF(float(parts[0]), -float(parts[1]))
            parts = coordinates.pop(0).split(",")
            point2 = QPointF(float(parts[0]), -float(parts[1]))
            parts = coordinates.pop(0).split(",")
            point3 = QPointF(float(parts[0]), -float(parts[1]))
            path.cubicTo(point1, point2, point3)

        self._arrow = None
        if end_point is not None:
            # draw arrow
            self._arrow = QGraphicsPolygonItem()
            polygon = QPolygonF()
            polygon.append(point3)
            offset = QPointF(end_point - point3)
            corner1 = QPointF(-offset.y(), offset.x()) * 0.35
            corner2 = QPointF(offset.y(), -offset.x()) * 0.35
            polygon.append(point3 + corner1)
            polygon.append(end_point)
            polygon.append(point3 + corner2)
            self._arrow.setPolygon(polygon)
            self._arrow.hoverEnterEvent = self._handle_hoverEnterEvent
            self._arrow.hoverLeaveEvent = self._handle_hoverLeaveEvent
            self._arrow.setAcceptHoverEvents(True)

        self._edgetooltip = None
        if edgetooltip is not None:
            edgetooltip = edgetooltip.replace("\\n", "<br/>")
            self.setToolTip(edgetooltip)
            self._edgetooltip = edgetooltip

        self._path = QGraphicsPathItem(parent)
        self._path.setPath(path)
        self.addToGroup(self._path)

        self.set_node_color()
        self.set_label_color()

    def add_to_scene(self, scene):
        scene.addItem(self)
        if self._label is not None:
            scene.addItem(self._label)
        if self._arrow is not None:
            scene.addItem(self._arrow)

    def setToolTip(self, tool_tip):
        super(EdgeItem, self).setToolTip(tool_tip)
        if self._label is not None:
            self._label.setToolTip(tool_tip)
        if self._arrow is not None and self._edgetooltip is None:
            self._arrow.setToolTip(tool_tip)

    def add_sibling_edge(self, edge):
        self._sibling_edges.add(edge)

    def set_node_color(self, color=None):
        if color is None:
            self._label_pen.setColor(self._default_text_color)
            self._text_brush.setColor(self._default_color)
            if self._shape_brush.isOpaque():
                self._shape_brush.setColor(self._default_edge_color)
            self._edge_pen.setColor(self._default_edge_color)
        else:
            self._label_pen.setColor(color)
            self._text_brush.setColor(color)
            if self._shape_brush.isOpaque():
                self._shape_brush.setColor(color)
            self._edge_pen.setColor(color)

        self._path.setPen(self._edge_pen)
        if self._arrow is not None:
            self._arrow.setBrush(self._shape_brush)
            self._arrow.setPen(self._edge_pen)

    def set_label_color(self, color=None):
        if color is None:
            self._label_pen.setColor(self._default_text_color)
        else:
            self._label_pen.setColor(color)

        if self._label is not None:
            self._label.setBrush(self._text_brush)
            self._label.setPen(self._label_pen)

    def _handle_hoverEnterEvent(self, event):
        # hovered edge item in red
        self.set_node_color(self._COLOR_RED)
        self.set_label_color(self._COLOR_RED)

        if self._highlight_level > 1:
            if self.from_node != self.to_node:
                # from-node in blue
                self.from_node.set_node_color(self._COLOR_BLUE)
                # to-node in green
                self.to_node.set_node_color(self._COLOR_GREEN)
            else:
                # from-node/in-node in teal
                self.from_node.set_node_color(self._COLOR_TEAL)
                self.to_node.set_node_color(self._COLOR_TEAL)
        if self._highlight_level > 2:
            # sibling edges in orange
            for sibling_edge in self._sibling_edges:
                sibling_edge.set_node_color(self._COLOR_ORANGE)

    def _handle_hoverLeaveEvent(self, event):
        self.set_node_color()
        self.set_label_color()
        if self._highlight_level > 1:
            self.from_node.set_node_color()
            self.to_node.set_node_color()
        if self._highlight_level > 2:
            for sibling_edge in self._sibling_edges:
                sibling_edge.set_node_color()


POINTS_PER_INCH = 72


# hack required by pydot
def get_unquoted(item, name):
    value = item.get(name)
    if value is None:
        return None
    try:
        return value.strip('"\n"')
    except AttributeError:
        # not part of the string family
        return value


# approximately, for workarounds (TODO: get this from dotfile somehow)
LABEL_HEIGHT = 30


# Class generating Qt Elements from doctcode
class DotToQtGenerator:
    def __init__(self):
        pass

    def getNodeItemForSubgraph(self, subgraph, highlight_level, scene=None):
        # let pydot imitate pygraphviz api
        attr = {}
        for name in subgraph.get_attributes().keys():
            value = get_unquoted(subgraph, name)
            attr[name] = value
        obj_dic = subgraph.__getattribute__("obj_dict")
        for name in obj_dic:
            if name not in ["nodes", "attributes", "parent_graph"] and obj_dic[name] is not None:
                attr[name] = get_unquoted(obj_dic, name)
            elif name == "nodes":
                for key in obj_dic["nodes"]["graph"][0]["attributes"]:
                    attr[key] = get_unquoted(obj_dic["nodes"]["graph"][0]["attributes"], key)
        subgraph.attr = attr

        bb = subgraph.attr.get("bb", None)
        if bb is None:
            # no bounding box
            return None
        bb = bb.strip('"').split(",")
        if len(bb) < 4:
            # bounding box is empty
            return None
        bounding_box = QRectF(0, 0, float(bb[2]) - float(bb[0]), float(bb[3]) - float(bb[1]))
        if "lp" in subgraph.attr:
            label_pos = subgraph.attr["lp"].strip('"').split(",")
        else:
            label_pos = (
                float(bb[0]) + (float(bb[2]) - float(bb[0])) / 2,
                float(bb[1]) + (float(bb[3]) - float(bb[1])) - LABEL_HEIGHT / 2,
            )
        bounding_box.moveCenter(
            QPointF(
                float(bb[0]) + (float(bb[2]) - float(bb[0])) / 2,
                -float(bb[1]) - (float(bb[3]) - float(bb[1])) / 2,
            )
        )
        name = subgraph.attr.get("label", "")
        color = QColor(subgraph.attr["color"]) if "color" in subgraph.attr else None
        subgraph_nodeitem = NodeItem(
            highlight_level,
            bounding_box,
            label=name,
            shape="box",
            color=color,
            parent=scene.activePanel() if scene is not None else None,
            label_pos=QPointF(float(label_pos[0]), -float(label_pos[1])),
        )
        bounding_box = QRectF(bounding_box)
        # With clusters we have the problem that mouse hovers cannot
        # decide whether to be over the cluster or a subnode. Using
        # just the "title area" solves this. TODO: Maybe using a
        # border region would be even better (multiple RectF)
        bounding_box.setHeight(LABEL_HEIGHT)
        subgraph_nodeitem.set_hovershape(bounding_box)

        if scene is not None:
            scene.addItem(subgraph_nodeitem)
        return subgraph_nodeitem

    def getNodeItemForNode(self, node, highlight_level, scene=None):
        """Return a pyqt NodeItem object, or None in case of error or invisible style."""
        # let pydot imitate pygraphviz api
        attr = {}
        for name in node.get_attributes().keys():
            value = get_unquoted(node, name)
            attr[name] = value
        obj_dic = node.__getattribute__("obj_dict")
        for name in obj_dic:
            if name not in ["attributes", "parent_graph"] and obj_dic[name] is not None:
                attr[name] = get_unquoted(obj_dic, name)
        node.attr = attr

        if node.attr.get("style") == "invis":
            return None

        color = QColor(node.attr["color"]) if "color" in node.attr else None

        name = node.attr.get("label", node.attr.get("name"))
        if name is None:
            print("Error, no label defined for node with attr: %s" % node.attr)
            return None

        name = codecs.escape_decode(name)[0].decode("utf-8")

        # decrease rect by one so that edges do not reach inside
        bb_width = node.attr.get("width", len(name) / 5)
        bb_height = node.attr.get("height", 1.0)
        bounding_box = QRectF(
            0, 0, POINTS_PER_INCH * float(bb_width) - 1.0, POINTS_PER_INCH * float(bb_height) - 1.0
        )
        pos = node.attr.get("pos", "0,0").split(",")
        bounding_box.moveCenter(QPointF(float(pos[0]), -float(pos[1])))

        node_item = NodeItem(
            highlight_level=highlight_level,
            bounding_box=bounding_box,
            label=name,
            shape=node.attr.get("shape", "ellipse"),
            color=color,
            tooltip=node.attr.get("tooltip"),
            parent=scene.activePanel() if scene is not None else None,
            # label_pos=None
        )
        if scene is not None:
            scene.addItem(node_item)
        return node_item

    def addEdgeItem(
        self, edge, nodes, edges, highlight_level, same_label_siblings=False, scene=None
    ):
        """
        Add EdgeItem by data in edge to edges.

        :param same_label_siblings:
            if true, edges with same label will be considered siblings (collective highlighting)
        """
        # let pydot imitate pygraphviz api
        attr = {}
        for name in edge.get_attributes().keys():
            value = get_unquoted(edge, name)
            attr[name] = value
        edge.attr = attr

        style = edge.attr.get("style")
        if style == "invis":
            return

        label = edge.attr.get("label", None)
        label_pos = edge.attr.get("lp", None)
        label_center = None
        if label_pos is not None:
            label_pos = label_pos.split(",")
            label_center = QPointF(float(label_pos[0]), -float(label_pos[1]))

        # try pydot, fallback for pygraphviz
        source_node = edge.get_source() if hasattr(edge, "get_source") else edge[0]
        destination_node = edge.get_destination() if hasattr(edge, "get_destination") else edge[1]

        # create edge with from-node and to-node
        edge_pos = edge.attr.get("pos")
        if edge_pos is None:
            return
        if label is not None:
            label = codecs.escape_decode(label)[0].decode("utf-8")

        penwidth = int(edge.attr.get("penwidth", 1))

        color = None
        if "colorR" in edge.attr and "colorG" in edge.attr and "colorB" in edge.attr:
            r = edge.attr["colorR"]
            g = edge.attr["colorG"]
            b = edge.attr["colorB"]
            color = QColor(float(r), float(g), float(b))

        edge_item = EdgeItem(
            highlight_level=highlight_level,
            spline=edge_pos,
            label_center=label_center,
            label=label,
            from_node=nodes[source_node],
            to_node=nodes[destination_node],
            penwidth=penwidth,
            parent=scene.activePanel() if scene is not None else None,
            edge_color=color,
            style=style,
            edgetooltip=edge.attr.get("edgetooltip"),
        )

        if same_label_siblings:
            if label is None:
                # for sibling detection
                label = "%s_%s" % (source_node, destination_node)
            # symmetrically add all sibling edges with same label
            if label in edges:
                for sibling in edges[label]:
                    edge_item.add_sibling_edge(sibling)
                    sibling.add_sibling_edge(edge_item)

        edge_name = source_node.strip('"\n"') + "_TO_" + destination_node.strip('"\n"')
        if label is not None:
            edge_name = edge_name + "_" + label

        if edge_name not in edges:
            edges[edge_name] = []
        edges[edge_name].append(edge_item)
        if scene is not None:
            edge_item.add_to_scene(scene)

    def dotcode_to_qt_items(self, dotcode, highlight_level, same_label_siblings=False, scene=None):
        """
        Take dotcode, run layout, and creates qt items based on the dot layout.

        Returns two dicts, one mapping node names to Node_Item, one mapping edge names to lists of
            Edge_Item.
        :param same_label_siblings:
            if true, edges with same label will be considered siblings (collective highlighting)
        """
        # layout graph
        if dotcode is None:
            return {}, {}
        graph = pydot.graph_from_dot_data(dotcode)
        if isinstance(graph, list):
            graph = graph[0]

        nodes = self.parse_nodes(graph, highlight_level, scene=scene)
        edges = self.parse_edges(graph, nodes, highlight_level, same_label_siblings, scene=scene)
        return nodes, edges

    def parse_nodes(self, graph, highlight_level, scene=None):
        """Recursively search all nodes inside the graph and all subgraphs."""
        # let pydot imitate pygraphviz api
        graph.nodes_iter = graph.get_node_list
        graph.subgraphs_iter = graph.get_subgraph_list

        nodes = {}
        for subgraph in graph.subgraphs_iter():
            subgraph_nodeitem = self.getNodeItemForSubgraph(subgraph, highlight_level, scene=scene)
            nodes.update(self.parse_nodes(subgraph, highlight_level, scene=scene))
            # skip subgraphs with empty bounding boxes
            if subgraph_nodeitem is None:
                continue

            subgraph.nodes_iter = subgraph.get_node_list
            nodes[subgraph.get_name()] = subgraph_nodeitem
            for node in subgraph.nodes_iter():
                if node.get_name() == r'"\n"':
                    continue
                # hack required by pydot
                if node.get_name() in ("graph", "node", "empty"):
                    continue
                nodes[node.get_name()] = self.getNodeItemForNode(node, highlight_level, scene=scene)
        for node in graph.nodes_iter():
            # hack required by pydot
            if node.get_name() == r'"\n"':
                continue
            if node.get_name() in ("graph", "node", "empty"):
                continue
            nodes[node.get_name()] = self.getNodeItemForNode(node, highlight_level, scene=scene)
        return nodes

    def parse_edges(self, graph, nodes, highlight_level, same_label_siblings, scene=None):
        """Recursively search all edges inside the graph and all subgraphs."""
        # let pydot imitate pygraphviz api
        graph.subgraphs_iter = graph.get_subgraph_list
        graph.edges_iter = graph.get_edge_list

        edges = {}
        for subgraph in graph.subgraphs_iter():
            subgraph.edges_iter = subgraph.get_edge_list
            edges.update(
                self.parse_edges(subgraph, nodes, highlight_level, same_label_siblings, scene=scene)
            )
            for edge in subgraph.edges_iter():
                self.addEdgeItem(
                    edge,
                    nodes,
                    edges,
                    highlight_level=highlight_level,
                    same_label_siblings=same_label_siblings,
                    scene=scene,
                )

        for edge in graph.edges_iter():
            self.addEdgeItem(
                edge,
                nodes,
                edges,
                highlight_level=highlight_level,
                same_label_siblings=same_label_siblings,
                scene=scene,
            )

        return edges


# Reference implementation for a dotcode factory
class PydotFactory:
    def __init__(self):
        pass

    def escape_label(self, name):
        if name in ["graph", "subgraph", "node", "edge"]:
            ret = "%s_" % name
        else:
            ret = name
        return ret

    def escape_name(self, name):
        ret = quote(name.strip())
        ret = ret.replace("/", "__")
        ret = ret.replace("%", "_")
        ret = ret.replace("-", "_")
        return self.escape_label(ret)

    def get_graph(
        self,
        graph_type="digraph",
        rank="same",
        simplify=True,
        rankdir="TB",
        ranksep=0.2,
        compound=True,
    ):
        graph = pydot.Dot(
            "graphname", graph_type=graph_type, rank=rank, rankdir=rankdir, simplify=simplify
        )
        graph.set_ranksep(ranksep)
        graph.set_compound(compound)

        return graph

    def add_node_to_graph(
        self, graph, nodename, nodelabel=None, shape="box", color=None, url=None, tooltip=None
    ):
        """
        Create a node item for this factory, adds it to the graph.

        Node name can vary from label but must always be same for the same node label
        """
        if nodename is None or nodename == "":
            raise ValueError("Empty Node name")
        if nodelabel is None:
            nodelabel = nodename
        node = pydot.Node(self.escape_name(nodename))
        node.set_shape(shape)
        node.set_label(self.escape_label(nodelabel))
        if tooltip is not None:
            node.set_tooltip(tooltip)
        elif url is not None:
            node.set_tooltip(url)
        if url is not None:
            node.set_URL(self.escape_name(url))
        if color is not None:
            node.set_color(color)
        graph.add_node(node)

    def add_subgraph_to_graph(
        self,
        graph,
        subgraphname,
        rank="same",
        simplify=True,
        rankdir="TB",
        ranksep=0.2,
        compound=True,
        color=None,
        shape="box",
        style="bold",
        subgraphlabel=None,
    ):
        """
        Create a cluster subgraph item for this factory, adds it to the graph.

        cluster name can vary from label but must always be same for the same node label.
        Most layouters require cluster names to start with cluster.
        """
        if subgraphname is None or subgraphname == "":
            raise ValueError("Empty subgraph name")
        g = pydot.Cluster(
            self.escape_name(subgraphname), rank=rank, rankdir=rankdir, simplify=simplify
        )
        if "set_style" in g.__dict__:
            g.set_style(style)
        if "set_shape" in g.__dict__:
            g.set_shape(shape)
        g.set_compound(compound)
        g.set_ranksep(ranksep)
        subgraphlabel = subgraphname if subgraphlabel is None else subgraphlabel
        subgraphlabel = self.escape_label(subgraphlabel)
        if subgraphlabel:
            g.set_label(subgraphlabel)
        if "set_color" in g.__dict__:
            if color is not None:
                g.set_color(color)
        graph.add_subgraph(g)
        return g

    def add_edge_to_graph(
        self,
        graph,
        nodename1,
        nodename2,
        label=None,
        url=None,
        style=None,
        penwidth=1,
        color=None,
        edgetooltip=None,
    ):
        edge = pydot.Edge(self.escape_name(nodename1), self.escape_name(nodename2))
        if label is not None and label != "":
            edge.set_label(label)
        if url is not None:
            edge.set_URL(self.escape_name(url))
        if style is not None:
            edge.set_style(style)
        edge.obj_dict["attributes"]["penwidth"] = str(penwidth)
        if color is not None:
            edge.obj_dict["attributes"]["colorR"] = str(color[0])
            edge.obj_dict["attributes"]["colorG"] = str(color[1])
            edge.obj_dict["attributes"]["colorB"] = str(color[2])
        if edgetooltip is not None:
            edge.obj_dict["attributes"]["edgetooltip"] = edgetooltip
        graph.add_edge(edge)

    def create_dot(self, graph):
        dot = graph.create_dot()
        if not isinstance(dot, str):
            dot = dot.decode()
        # sadly pydot generates line wraps cutting between numbers
        return dot.replace("\\%s" % os.linesep, "").replace("\\\n", "")


class InteractiveGraphicsView(QGraphicsView):
    def __init__(self, parent=None):
        super(InteractiveGraphicsView, self).__init__(parent)
        self.setObjectName("InteractiveGraphicsView")

        self._last_pan_point = None
        self._last_scene_center = None

    def mousePressEvent(self, mouse_event):
        self._last_pan_point = mouse_event.pos()
        self._last_scene_center = self._map_to_scene_f(QRectF(self.frameRect()).center())
        self.setCursor(Qt.CursorShape.ClosedHandCursor)

    def mouseReleaseEvent(self, mouse_event):
        self.setCursor(Qt.CursorShape.OpenHandCursor)
        self._last_pan_point = None

    def mouseMoveEvent(self, mouse_event):
        if self._last_pan_point is not None:
            delta_scene = self.mapToScene(mouse_event.pos()) - self.mapToScene(self._last_pan_point)
            if not delta_scene.isNull():
                self.centerOn(self._last_scene_center - delta_scene)
                self._last_scene_center -= delta_scene
            self._last_pan_point = mouse_event.pos()
        QGraphicsView.mouseMoveEvent(self, mouse_event)

    def wheelEvent(self, wheel_event):
        if wheel_event.modifiers() == Qt.KeyboardModifier.NoModifier:
            try:
                delta = wheel_event.angleDelta().y()
            except AttributeError:
                delta = wheel_event.delta()
            delta = max(min(delta, 480), -480)
            mouse_before_scale_in_scene = self.mapToScene(wheel_event.position().toPoint())

            scale_factor = 1 + (0.2 * (delta / 120.0))
            scaling = QTransform(scale_factor, 0, 0, scale_factor, 0, 0)
            self.setTransform(self.transform() * scaling)

            mouse_after_scale_in_scene = self.mapToScene(wheel_event.position().toPoint())
            center_in_scene = self.mapToScene(self.frameRect().center())
            self.centerOn(
                center_in_scene + mouse_before_scale_in_scene - mouse_after_scale_in_scene
            )

            wheel_event.accept()
        else:
            QGraphicsView.wheelEvent(self, wheel_event)

    def _map_to_scene_f(self, pointf):
        point = pointf.toPoint()
        if pointf.x() == point.x() and pointf.y() == point.y():
            # map integer coordinates
            return self.mapToScene(point)
        elif pointf.x() == point.x():
            # map integer x and decimal y coordinates
            pointA = self.mapToScene((pointf + QPointF(0, -0.5)).toPoint())
            pointB = self.mapToScene((pointf + QPointF(0, 0.5)).toPoint())
            return (pointA + pointB) / 2.0
        elif pointf.y() == point.y():
            # map decimal x  and integer y and coordinates
            pointA = self.mapToScene((pointf + QPointF(-0.5, 0)).toPoint())
            pointB = self.mapToScene((pointf + QPointF(0.5, 0)).toPoint())
            return (pointA + pointB) / 2.0
        else:
            # map decimal coordinates
            pointA = self.mapToScene((pointf + QPointF(-0.5, -0.5)).toPoint())
            pointB = self.mapToScene((pointf + QPointF(-0.5, 0.5)).toPoint())
            pointC = self.mapToScene((pointf + QPointF(0.5, -0.5)).toPoint())
            pointD = self.mapToScene((pointf + QPointF(0.5, 0.5)).toPoint())
            return (pointA + pointB + pointC + pointD) / 4.0
