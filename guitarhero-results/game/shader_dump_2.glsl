precision highp int;
#ifdef GL_ES
precision highp float;
#endif

uniform mat4 ig_matrix_mvp;

attribute vec4 ig_vertex_position;
attribute vec4 ig_vertex_color;

varying vec4 v_color;

void main()
{
	gl_Position = ig_matrix_mvp * ig_vertex_position;
	v_color = ig_vertex_color;
}