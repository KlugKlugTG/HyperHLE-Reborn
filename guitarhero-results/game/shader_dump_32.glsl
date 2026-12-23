precision highp int;
//EntryPoint slidefxVS
#define slidefxVS main
// Slideshow effect material

#ifdef GL_ES
precision highp float;
#endif

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;
uniform mat4 _texMatrix;// : ig_matrix_texture;

attribute vec4 ig_vertex_position;
attribute vec2 ig_vertex_texcoord;

varying vec2 v_TexCoord;

void main()
{
	gl_Position = _mvpMatrix * ig_vertex_position;
	v_TexCoord = (_texMatrix * vec4(ig_vertex_texcoord.x, ig_vertex_texcoord.y, 0.0, 1.0)).xy;
}