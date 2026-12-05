precision highp int;
//EntryPoint dynamiclightmapVS
#define dynamiclightmapVS main
// Dynamic Lightmap Material

#ifdef GL_ES
precision highp float;
#endif

///////////////////////////////////////////////
// Constants and Samplers
///////////////////////////////////////////////

uniform mat4 _mvpMatrix;// : ig_matrix_mvp;
uniform mat3 _normalMatrix;// : gh_matrix_modelview;
uniform vec4 _lightDirectionKey;// : gh_light_direction_key;
uniform vec4 _lightDirectionFill[6];// : gh_light_direction_fill;

///////////////////////////////////////////////
// Shader input and output structures
///////////////////////////////////////////////

attribute vec4 ig_vertex_position;
attribute vec2 ig_vertex_texcoord;

varying vec2 v_TexCoord;
varying vec3 v_LightVecKey;
varying vec3 v_LightVecFill0;
varying vec3 v_LightVecFill1;
varying vec3 v_LightVecFill2;
varying vec3 v_LightVecFill3;
varying vec3 v_LightVecFill4;
varying vec3 v_LightVecFill5;

///////////////////////////////////////////////
// Vertex Shader
///////////////////////////////////////////////

void main()
{
	gl_Position = _mvpMatrix * ig_vertex_position;
	v_TexCoord = ig_vertex_texcoord;
	
	v_LightVecKey = _normalMatrix * _lightDirectionKey.xyz;
	
	v_LightVecFill0 = _normalMatrix * _lightDirectionFill[0].xyz;
	v_LightVecFill1 = _normalMatrix * _lightDirectionFill[1].xyz;
	v_LightVecFill2 = _normalMatrix * _lightDirectionFill[2].xyz;
	v_LightVecFill3 = _normalMatrix * _lightDirectionFill[3].xyz;
	v_LightVecFill4 = _normalMatrix * _lightDirectionFill[4].xyz;
	v_LightVecFill5 = _normalMatrix * _lightDirectionFill[5].xyz;
}
