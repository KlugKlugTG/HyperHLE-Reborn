precision highp int;
//EntryPoint composeVS
#define composeVS main
// Post process composition

#ifdef GL_ES
precision highp float;
#endif

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;

attribute vec4 ig_vertex_position;
attribute vec2 ig_vertex_texcoord;

varying vec2 v_TexCoord;

void main()
{
	gl_Position = _mvpMatrix * ig_vertex_position;
	v_TexCoord = ig_vertex_texcoord;
}