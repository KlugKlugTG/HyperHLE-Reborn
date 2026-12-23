precision highp int;
//EntryPoint blurVS
#define blurVS main
// Separable Gaussian blur

#ifdef GL_ES
precision highp float;
#endif

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;
uniform vec4 _texelOffset;

attribute vec4 ig_vertex_position;
attribute vec2 ig_vertex_texcoord;

varying vec2 v_TexCoord0;
varying vec2 v_TexCoord1;
varying vec2 v_TexCoord2;
varying vec2 v_TexCoord3;
varying vec2 v_TexCoord4;

void main()
{
	gl_Position = _mvpMatrix * ig_vertex_position;

	v_TexCoord0 = ig_vertex_texcoord - _texelOffset.zw;
	v_TexCoord1 = ig_vertex_texcoord - _texelOffset.xy;
	v_TexCoord2 = ig_vertex_texcoord;
	v_TexCoord3 = ig_vertex_texcoord + _texelOffset.xy;
	v_TexCoord4 = ig_vertex_texcoord + _texelOffset.zw;
}